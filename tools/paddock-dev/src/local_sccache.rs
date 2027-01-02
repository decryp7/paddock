//! A local sccache for agents' Rust builds (user decision 2026-11-16; docs/research/sccache-basedirs-2026-11-16.md).
//!
//! `RUSTC_WRAPPER` is set by this tool for the builds it starts (the push gates, `./dev gen check`, heavy's own build) and by
//! `eval "$(./dev sccache env)"` for an agent's own cargo calls; never in the user's shell. One server on sccache's default port,
//! started on demand, with sccache's local disk cache (`SCCACHE_DIR`, `SCCACHE_CACHE_SIZE` from the environment, which the
//! machine's shell profile already sets). No service. The backend is one setting, `PADDOCK_SCCACHE_BACKEND`: `auto` (the default: the
//! local disk first with the shared RustFS store behind it, like CI's `s3` backend, when the credentials file is there and the store
//! answers its health check; the local disk alone, with a notice or warning naming the cause, when not; [`choose`]), `local`
//! (the disk only) or `s3` (sccache's own S3 support alone, for a shared cache such as RustFS; [`S3`]). The server is started with a listed environment
//! ([`PASS`]) so no other remote-backend variable (`SCCACHE_REDIS*` and the like) ever reaches it, and a server already running on the
//! port with another cache or folder is left alone and not used. S3 credentials are read from an env file outside the repository
//! (or the caller's `AWS_*` variables), handed to the server only, never printed or logged: the output says `configured` or `missing`.
//!
//! The pinned release (the same version and checksums as CI, [`crate::ci_setup_rust`]) is installed under
//! `<tool cache>/tools/sccache/<version>/`, never into `~/.cargo`. Any failure (no pin for this OS, no network, a bad checksum, a server
//! that does not start or answers with another cache) turns the wrapper off with one `::warning::` and the build runs without it
//! (ER-27). CI is untouched: `CI` or `GITHUB_ACTIONS` in the environment turns this off, and so does `PADDOCK_SCCACHE=off`.
//! The build folder reaches cargo as `--config build.target-dir` ([`crate::cargo_target`]): the wrapper only pays when no
//! `CARGO_*` variable names the folder.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

mod listener;
#[cfg(test)]
mod private_run;
mod probe;

use crate::ci_setup_rust::{SCCACHE_VERSION, pin_for, sha256_file};
use crate::ci_tool::{NETWORK_ENV, Output, ToolCall, tail};
use crate::kept_names::{For, Kept};
use crate::log_text::or_warn;
use crate::look;
use crate::sccache_answer::{self, Answer, cache_mode};
use crate::tool_cache;
use listener::{listener_command, listener_has_children, listener_pid};
use paddock_ci_config::settings::declared::{
    PADDOCK_SCCACHE_S3_BUCKET, PADDOCK_SCCACHE_S3_ENDPOINT, PADDOCK_SCCACHE_S3_PREFIX, PADDOCK_SCCACHE_S3_REGION, PADDOCK_SCCACHE_S3_SSL,
};
use paddock_ci_config::settings::sccache::{
    CI_KEY_ENV, CLIENT_ENV, IdleEnd, basedir_vars, ci_prefix, multilevel_settings, s3_endpoint, survival_vars,
};
use paddock_ci_config::settings::{EnvMap, Layered, Settings};
use paddock_ci_config::settings::{PADDOCK_SCCACHE, PADDOCK_SCCACHE_BACKEND, PADDOCK_SCCACHE_ENV_FILE, PADDOCK_SCCACHE_RELEASES};
use paddock_env::MapVars;
use paddock_env::hang_guard::at_most;
use paddock_env::{There, there};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The port of the machine's one shared server (sccache's own default).
const DEFAULT_PORT: u16 = 4226;

/// What the sccache children get from the caller besides the base list: only the local-cache settings and logging.
const PASS: [&str; 1] = ["SCCACHE_SERVER_PORT"];

/// The cache size when the environment names none (the machine's profile sets 60G; the research note's start size is 30 GiB).
pub const DEFAULT_SIZE: &str = "30G";

/// The shared store's bucket when `PADDOCK_SCCACHE_S3_BUCKET` names none.
pub const DEFAULT_S3_BUCKET: &str = match PADDOCK_SCCACHE_S3_BUCKET.default {
    Some(v) => v,
    None => panic!("PADDOCK_SCCACHE_S3_BUCKET declares no default"),
};

/// What `--show-adv-stats` prints as the cache location of a server started with the two-level chain (sccache 0.19.0, measured).
pub const MULTILEVEL_LOCATION: &str = "Multi-level (2 levels)";

/// The key prefix of this machine's S3 level: CI's own for the same OS and arch (`paddock-ci/<OS>-<arch>`,
/// [`ci_prefix`], the one definition), so a local build can reuse what CI stored and CI what a local build
/// stored. A release reads the store too, so an entry of a local build can go into one (accepted in the amendment of 2027-01-01 to ADR 0085).
pub fn default_prefix() -> String {
    ci_prefix(crate::ci_setup_rust::host_runner_os(), std::env::consts::ARCH)
}

/// The prefix the local servers used before [`default_prefix`]: a server still running with it is ours and is restarted once.
const LEGACY_PREFIX: &str = "paddock";

/// The server's port: the caller's `SCCACHE_SERVER_PORT`, else sccache's default.
pub fn server_port(env: &HashMap<String, String>) -> String {
    env.get("SCCACHE_SERVER_PORT")
        .filter(|p| !p.is_empty())
        .cloned()
        .unwrap_or_else(|| DEFAULT_PORT.to_string())
}

/// Whether a server listens on a port ([`listening`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listening {
    /// Somebody took the connection.
    Yes,
    /// The system refused it. Windows does that too when a server is there and its queue is full, so a start after this answer can still
    /// meet a server ([`already_running`]).
    No,
    /// Neither, and why.
    NotKnown(String),
}

/// The longest wait for a connection to this machine. Windows says its "no" after 2.1 s, and Linux sends a lost first packet again after 1 s
/// and 3 s, so a shorter wait would take the clock for the answer (measured on 29 December 2026, docs/benchmarks.md).
const CONNECT_LIMIT: Duration = Duration::from_secs(5);

/// [`CONNECT_LIMIT`] in a program; a test waits for a late answer.
const fn connect_limit() -> Duration {
    at_most(CONNECT_LIMIT)
}

/// Whether a server listens on [`server_port`] on this machine (sccache listens on 127.0.0.1). Which server it is, ours or not, is decided by
/// what it answers ([`sccache_answer`]).
pub fn listening(env: &HashMap<String, String>) -> Listening {
    let port = server_port(env);
    let Ok(number) = port.parse::<u16>() else {
        return Listening::NotKnown(format!("`{port}` is not a port"));
    };
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], number));
    // clock: matter — a wait that runs out is "not known"
    heard(std::net::TcpStream::connect_timeout(&address, connect_limit()))
}

/// What the end of a try to connect says.
fn heard<T>(tried: std::io::Result<T>) -> Listening {
    match tried {
        Ok(_) => Listening::Yes,
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => Listening::No,
        Err(e) => Listening::NotKnown(e.to_string()),
    }
}

/// Whether [`prepare`] may download the pinned release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Install {
    /// `./dev sccache env`: install the pinned release when it is not there.
    OnDemand,
    /// A typed step: only the server matters, for the step's cargo goes through the wrapper that the machine's configuration names.
    ServerOnly,
    /// A tool that starts builds (the push gates, `gen check`): use the installed release; never fetch anything in a gate's path.
    Never,
}

/// A working wrapper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ready {
    /// The sccache binary.
    pub bin: PathBuf,
    /// The variables a build gets: `RUSTC_WRAPPER` and the cache settings the server runs with.
    pub vars: Vec<(String, String)>,
}

/// Whether the wrapper is on for this run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Build with it.
    Ready(Ready),
    /// Build without it. `warn`: say so (a failure); not for a choice (CI, `PADDOCK_SCCACHE=off`, a caller's own wrapper).
    Off {
        /// Why, and what to do next.
        reason: String,
        /// A failure the person should see.
        warn: bool,
    },
}

impl Outcome {
    /// The wrapper, when on.
    pub fn ready(&self) -> Option<&Ready> {
        match self {
            Outcome::Ready(r) => Some(r),
            Outcome::Off { .. } => None,
        }
    }
}

fn off(reason: impl Into<String>, warn: bool) -> Outcome {
    Outcome::Off {
        reason: reason.into(),
        warn,
    }
}

/// A choice that turns the wrapper off before anything is touched: CI, `PADDOCK_SCCACHE=off`, a wrapper the caller set.
pub fn declined(env: &HashMap<String, String>) -> Option<String> {
    let set = |k: &str| env.get(k).is_some_and(|v| !v.is_empty());
    if env.get(PADDOCK_SCCACHE.name).is_some_and(|v| v == "off") {
        Some("PADDOCK_SCCACHE=off".into())
    } else if set("CI") || set("GITHUB_ACTIONS") {
        Some("this is a CI run (CI keeps its own setup-rust)".into())
    } else if set("RUSTC_WRAPPER") && !names_our_shim(env) {
        let wrapper = &env["RUSTC_WRAPPER"];
        Some(
            if Path::new(wrapper).file_stem().is_some_and(|s| s.eq_ignore_ascii_case("sccache")) {
                format!(
                    "RUSTC_WRAPPER is already set ({wrapper}) to sccache itself: cc-rs wraps clang-cl in it and sccache 0.19 cannot probe clang-cl, so every `cargo xwin` lint that compiles C fails. Next: remove it from the shell profile and run `eval \"$(./dev sccache env)\"`, whose shim leaves clang-cl alone"
                )
            } else {
                format!("RUSTC_WRAPPER is already set ({wrapper})")
            },
        )
    } else {
        None
    }
}

/// Whether the caller's `RUSTC_WRAPPER` is a shim of ours: a build script and every row of a gate have it, and so has a shell that loaded
/// `sccache env`. This tool set it, so it is no choice of a person.
fn names_our_shim(env: &HashMap<String, String>) -> bool {
    let folder = env.get("RUSTC_WRAPPER").and_then(|w| Path::new(w).parent()?.file_name());
    folder.is_some_and(|d| d == SHIM_DIR)
}

/// The cache folder: the caller's `SCCACHE_DIR` (the machine's profile), else `<tool cache>/sccache`. Beside a wrapper of ours it is the one
/// that [`Backend::build_vars`] gave the build, which can be the first level's.
pub fn cache_dir(env: &HashMap<String, String>) -> Result<String, String> {
    match env.get("SCCACHE_DIR").filter(|d| !d.is_empty()) {
        Some(d) if names_our_shim(env) => Ok(crate::ci_setup_rust::plain_of(d).to_string()),
        Some(d) => Ok(d.clone()),
        None => Ok(tool_cache::home(For::Kept(Kept::SccacheLocal), env)?
            .join("sccache")
            .display()
            .to_string()),
    }
}

/// The cache size: the caller's `SCCACHE_CACHE_SIZE`, else [`DEFAULT_SIZE`].
pub fn cache_size(env: &HashMap<String, String>) -> String {
    env.get("SCCACHE_CACHE_SIZE")
        .filter(|s| !s.is_empty())
        .cloned()
        .unwrap_or_else(|| DEFAULT_SIZE.into())
}

/// Where the pinned binary lives: `<tool cache>/tools/sccache/<version>/sccache`.
pub fn install_path(env: &HashMap<String, String>) -> Result<PathBuf, String> {
    Ok(tool_cache::home(For::Kept(Kept::SccacheLauncher), env)?
        .join("tools")
        .join("sccache")
        .join(SCCACHE_VERSION)
        .join(tool_cache::exe("sccache")))
}

/// The S3 settings of the shared cache (all but the credentials are plain settings, safe to print). Variables:
/// `PADDOCK_SCCACHE_S3_BUCKET` (required), `PADDOCK_SCCACHE_S3_ENDPOINT` (`host:port`, required), `PADDOCK_SCCACHE_S3_REGION` (default
/// `auto`), `PADDOCK_SCCACHE_S3_SSL` (`true` or `false`, default `false`), `PADDOCK_SCCACHE_S3_PREFIX` (default CI's for this OS and arch, [`default_prefix`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct S3 {
    /// The bucket.
    pub bucket: String,
    /// `host:port` of the S3 API.
    pub endpoint: String,
    /// The region (`auto` for a custom endpoint).
    pub region: String,
    /// Whether the endpoint speaks TLS.
    pub ssl: bool,
    /// The key prefix inside the bucket.
    pub prefix: String,
}

/// Where the cache lives: one setting, `PADDOCK_SCCACHE_BACKEND`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Backend {
    /// sccache's disk cache.
    Local {
        /// `SCCACHE_DIR`.
        dir: String,
        /// `SCCACHE_CACHE_SIZE`.
        size: String,
    },
    /// An S3-compatible object store (RustFS, MinIO), through sccache's own S3 support.
    S3(S3),
    /// The local disk first with the S3 store behind it (sccache's multi-level chain `disk,s3`), as CI's `s3` backend. The disk is
    /// a sibling folder of the plain one ([`crate::ci_setup_rust::s3_tier_of`]), so what S3 backfills never reaches the plain folder.
    Tiered {
        /// `SCCACHE_DIR` of the first level.
        dir: String,
        /// `SCCACHE_CACHE_SIZE`.
        size: String,
        /// The second level.
        s3: S3,
    },
}

impl Backend {
    /// The settings the server runs with (never a credential).
    pub fn vars(&self) -> Vec<(String, String)> {
        match self {
            Backend::Tiered { dir, size, s3 } => multilevel_settings(dir, size, &s3.bucket, &s3.endpoint, s3.ssl, &s3.prefix),
            Backend::Local { dir, size } => vec![("SCCACHE_DIR".into(), dir.clone()), ("SCCACHE_CACHE_SIZE".into(), size.clone())],
            Backend::S3(s) => vec![
                ("SCCACHE_BUCKET".into(), s.bucket.clone()),
                ("SCCACHE_ENDPOINT".into(), s.endpoint.clone()),
                ("SCCACHE_REGION".into(), s.region.clone()),
                ("SCCACHE_S3_USE_SSL".into(), s.ssl.to_string()),
                ("SCCACHE_S3_KEY_PREFIX".into(), s.prefix.clone()),
            ],
        }
    }

    /// The settings a build sees: the same, except that a tiered server's builds get the local disk only (no chain, no bucket, no key),
    /// so a server a later rustc starts itself serves from the disk instead of failing for lack of keys (as CI's `s3_build_settings`).
    pub fn build_vars(&self) -> Vec<(String, String)> {
        match self {
            Backend::Tiered { dir, size, .. } => {
                vec![("SCCACHE_DIR".into(), dir.clone()), ("SCCACHE_CACHE_SIZE".into(), size.clone())]
            }
            other => other.vars(),
        }
    }

    /// A line for a person: no credential in it.
    pub fn describe(&self) -> String {
        match self {
            Backend::Tiered { dir, size, s3 } => {
                format!(
                    "local disk {dir} ({size}), then S3 {} bucket {} prefix {}",
                    s3.endpoint, s3.bucket, s3.prefix
                )
            }
            Backend::Local { dir, size } => format!("local disk {dir} ({size})"),
            Backend::S3(s) => format!("S3 {} bucket {} prefix {}", s.endpoint, s.bucket, s.prefix),
        }
    }

    /// Whether its statistics say the running server uses this very cache (a server with another backend, bucket, prefix or folder is
    /// somebody else's, and is left alone). The comparison is exact: the quoted folder as sccache prints it
    /// (`Local disk: "<dir>"`), and for S3 `s3, name: <bucket>, prefix: /<prefix>/`. A prefix of its own never matches another's, and
    /// the folder `/a/b` never matches `/a/b2` or `/x/a/b`. (sccache's stats do not print the S3 endpoint.)
    pub fn matches_stats(&self, stats: &str) -> bool {
        if let Backend::Tiered { dir, s3, .. } = self {
            // The location line alone names no setup (any chain says it): the disk folder and the second level are read from the level
            // lines, so another folder, bucket or prefix is not reported as ours (ER-33).
            return location(stats).as_deref() == Some(MULTILEVEL_LOCATION)
                && level(stats, "L0 (disk)").as_deref() == Some(format!("Local disk: \"{dir}\"").as_str())
                && level(stats, "L1 (s3)").as_deref()
                    == Some(format!("s3, name: {}, prefix: /{}/", s3.bucket, s3.prefix.trim_matches('/')).as_str());
        }
        let want = match self {
            Backend::Tiered { .. } => unreachable!("answered above"),
            Backend::Local { dir, .. } => format!("Local disk: \"{dir}\""),
            Backend::S3(s) => format!("s3, name: {}, prefix: /{}/", s.bucket, s.prefix.trim_matches('/')),
        };
        location(stats).as_deref() == Some(want.as_str())
    }
}

/// The `Cache location` line of `--show-adv-stats`.
fn location(stats: &str) -> Option<String> {
    stats
        .lines()
        .find_map(|l| l.strip_prefix("Cache location"))
        .map(|r| r.trim().to_string())
}

/// The description line of one level of a multi-level server (`  L0 (disk)   Local disk: "<dir>"`), without its label. The descriptions
/// follow the `Cache location` line; the per-level counter lines (`  L0 (disk) hits   0`) come before it and start with the same label,
/// so only the lines after the location line are read (sccache 0.19.0, measured), and a line whose rest is not separated from the
/// label by a gap is a counter, not a description.
fn level(stats: &str, label: &str) -> Option<String> {
    stats
        .lines()
        .skip_while(|l| !l.starts_with("Cache location"))
        .skip(1)
        .find_map(|l| l.trim_start().strip_prefix(label).filter(|r| r.starts_with("  ")))
        .map(|r| r.trim().to_string())
}

/// Whether the stats are those of a server of ours that runs the chain on `plain_dir`'s sibling folder (what an `auto` run that fell back
/// to the disk keeps while the store is down: its second level fails soft). Another disk folder, or a chain whose second level is not an
/// S3 bucket, is not ours.
fn chain_on(stats: &str, plain_dir: &str) -> bool {
    location(stats).as_deref() == Some(MULTILEVEL_LOCATION)
        && level(stats, "L0 (disk)").as_deref() == Some(format!("Local disk: \"{}\"", crate::ci_setup_rust::s3_tier_of(plain_dir)).as_str())
        && level(stats, "L1 (s3)").is_some_and(|l| l.starts_with("s3, name: "))
}

/// The backend the environment asks for, or the cause and next step.
pub fn backend(env: &HashMap<String, String>) -> Result<Backend, String> {
    let get = |k: &str| env.get(k).map(|v| v.trim()).filter(|v| !v.is_empty());
    match get(PADDOCK_SCCACHE_BACKEND.name).unwrap_or("local") {
        "local" => Ok(Backend::Local {
            dir: cache_dir(env)?,
            size: cache_size(env),
        }),
        "s3" => {
            let vars = EnvMap(env);
            let st = Settings::new(&vars);
            let need = |d: &paddock_ci_config::settings::Decl| st.get(d).ok_or(format!("PADDOCK_SCCACHE_BACKEND=s3 needs {}", d.name));
            Ok(Backend::S3(S3 {
                bucket: need(PADDOCK_SCCACHE_S3_BUCKET)?,
                endpoint: need(PADDOCK_SCCACHE_S3_ENDPOINT)?,
                region: st.get_or_default(PADDOCK_SCCACHE_S3_REGION).unwrap_or_default(),
                ssl: st.is_on(PADDOCK_SCCACHE_S3_SSL),
                prefix: st.get(PADDOCK_SCCACHE_S3_PREFIX).unwrap_or_else(default_prefix),
            }))
        }
        other => Err(format!("PADDOCK_SCCACHE_BACKEND is `{other}`; it is auto, local or s3")),
    }
}

/// Why the shared store is not used by an `auto` run, and how loudly: no credentials file is a choice (a notice); a file that is
/// wrong or a store that does not answer is a warning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fallback {
    /// `::warning::` rather than `::notice::`.
    pub warn: bool,
    /// One sentence, never with a key in it.
    pub why: String,
}

/// The health check of the store before a run uses it: CI's own ([`crate::ci_setup_rust::s3_health_call`]), so the two never differ. It
/// is bounded in full (connect, DNS included, and total time) by curl's limits.
pub fn s3_alive(s3: &S3, env: &HashMap<String, String>) -> Result<(), String> {
    let url = crate::ci_setup_rust::s3_health_url(s3.ssl, &s3.endpoint);
    let ran = crate::ci_setup_rust::s3_health_call(&url).run(env, &mut std::io::sink());
    crate::ci_setup_rust::s3_health_verdict(&url, ran)
}

/// The backend this run uses. `auto` (the default) is the local disk first with the shared store behind it ([`Backend::Tiered`])
/// when the credentials are there and `probe` says the store answers, else the local disk with the [`Fallback`] cause; `local` and
/// `s3` are as asked ([`backend`]). The endpoint and bucket are `PADDOCK_SCCACHE_S3_ENDPOINT` and `PADDOCK_SCCACHE_S3_BUCKET` (the
/// same names CI's variables carry), else [`DEFAULT_S3_BUCKET`] for the bucket. The endpoint has no default (ER-62): unset, the run is the
/// local disk with a warning that names where to set it.
pub fn choose(env: &HashMap<String, String>, probe: &dyn Fn(&S3) -> Result<(), String>) -> Result<(Backend, Option<Fallback>), String> {
    let get = |k: &str| env.get(k).map(|v| v.trim()).filter(|v| !v.is_empty());
    if get(PADDOCK_SCCACHE_BACKEND.name).is_some_and(|b| b != "auto") {
        return backend(env).map(|b| (b, None));
    }
    let (dir, size) = (cache_dir(env)?, cache_size(env));
    let local = |why: String, warn: bool| {
        Ok((
            Backend::Local {
                dir: dir.clone(),
                size: size.clone(),
            },
            Some(Fallback { warn, why }),
        ))
    };
    match read_creds(env) {
        Ok(c) if c.status() == "configured" => {}
        Ok(_) => {
            return local(
                "no S3 credentials (AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY in the environment or in ~/.config/paddock/sccache-s3.env); the shared cache is not set up on this machine".into(),
                false,
            );
        }
        Err(e) => return local(e, true),
    }
    // The environment first, then the credentials file, then the declared defaults.
    let from_file = file_settings(env);
    let file_vars = from_file.iter().fold(MapVars::new(), |v, (k, x)| v.with(k, x.as_str()));
    let process = EnvMap(env);
    let layered = Layered(&[&process, &file_vars]);
    let setting = Settings::new(&layered);
    // The one reading of the endpoint variable (`parse_endpoint`, ER-22): `http://host:port`, `https://host:port` or `host:port`.
    let (tls, host_port) = match s3_endpoint(&setting) {
        Ok(v) => v,
        Err(e) => return local(e, true),
    };
    let s3 = S3 {
        bucket: setting.get_or_default(PADDOCK_SCCACHE_S3_BUCKET).unwrap_or_default(),
        endpoint: host_port,
        region: "auto".into(),
        ssl: tls,
        prefix: Settings::new(&process)
            .get(PADDOCK_SCCACHE_S3_PREFIX)
            .unwrap_or_else(default_prefix),
    };
    if let Err(e) = probe(&s3) {
        return local(e, true);
    }
    Ok((
        Backend::Tiered {
            dir: crate::ci_setup_rust::s3_tier_of(&dir),
            size,
            s3,
        },
        None,
    ))
}

/// The S3 credentials: where they are read from, and whether they are there. A value never appears in this type's `Debug` output
/// or in any message.
#[derive(Clone, PartialEq, Eq)]
pub struct Creds {
    pairs: Vec<(String, String)>,
    /// The key file was used while the caller's environment also held `AWS_*` variables, which are ignored for sccache.
    env_ignored: bool,
}

impl std::fmt::Debug for Creds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Creds({})", self.status())
    }
}

impl Creds {
    /// Whether the caller's own `AWS_*` variables were left out because the key file's keys were used (said once by [`prepare`]).
    pub fn env_ignored(&self) -> bool {
        self.env_ignored
    }

    /// `configured` or `missing`: the only thing ever printed about them.
    pub fn status(&self) -> &'static str {
        if self.pairs.iter().any(|(k, v)| k == "AWS_ACCESS_KEY_ID" && !v.is_empty())
            && self.pairs.iter().any(|(k, v)| k == "AWS_SECRET_ACCESS_KEY" && !v.is_empty())
        {
            "configured"
        } else {
            "missing"
        }
    }

    /// The variables for the server, and the values to mask in any logged command.
    pub fn pairs(&self) -> &[(String, String)] {
        &self.pairs
    }
}

/// The credentials file, outside the repository: `PADDOCK_SCCACHE_ENV_FILE`, else `$XDG_CONFIG_HOME/paddock/sccache-s3.env`, else
/// `~/.config/paddock/sccache-s3.env` (mode 600; two lines, `AWS_ACCESS_KEY_ID=...` and `AWS_SECRET_ACCESS_KEY=...`).
pub fn env_file(env: &HashMap<String, String>) -> Result<PathBuf, String> {
    let get = |k: &str| env.get(k).filter(|v| !v.is_empty());
    if let Some(f) = get(PADDOCK_SCCACHE_ENV_FILE.name) {
        return Ok(PathBuf::from(f));
    }
    let base = match (get("XDG_CONFIG_HOME"), get("HOME")) {
        (Some(x), _) => PathBuf::from(x),
        (None, Some(h)) => Path::new(h).join(".config"),
        _ => return Err("neither PADDOCK_SCCACHE_ENV_FILE, XDG_CONFIG_HOME nor HOME is set, so there is no credentials file".into()),
    };
    Ok(base.join("paddock").join("sccache-s3.env"))
}

/// Parses `NAME=value` lines (comments and blank lines skipped, an optional `export ` and quotes dropped), keeping only the two
/// AWS names: a file with other lines gives the server nothing else.
pub fn parse_env_file(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim().strip_prefix("export ").unwrap_or(l.trim());
            let (k, v) = l.split_once('=')?;
            let (k, v) = (k.trim(), v.trim().trim_matches(['"', '\'']));
            (matches!(k, "AWS_ACCESS_KEY_ID" | "AWS_SECRET_ACCESS_KEY") && !v.is_empty()).then(|| (k.to_string(), v.to_string()))
        })
        .collect()
}

/// The store's own settings the credentials file may hold, besides the keys: the Gitea repository variables `./dev setup` copies there
/// (ER-62). Neither is a secret (a test checks the declarations).
pub const FILE_SETTINGS: [&str; 2] = [PADDOCK_SCCACHE_S3_ENDPOINT.name, PADDOCK_SCCACHE_S3_BUCKET.name];

/// The store's own settings in the credentials file: the optional lines named by [`FILE_SETTINGS`]
/// (not secret; any other line is left to [`parse_env_file`] or ignored). They rank after the environment and before the defaults.
pub fn parse_env_settings(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim().strip_prefix("export ").unwrap_or(l.trim());
            let (k, v) = l.split_once('=')?;
            let (k, v) = (k.trim(), v.trim().trim_matches(['"', '\'']));
            (FILE_SETTINGS.contains(&k) && !v.is_empty()).then(|| (k.to_string(), v.to_string()))
        })
        .collect()
}

/// [`parse_env_settings`] of the credentials file; none when there is no file, and none with a warning when it cannot be read.
fn file_settings(env: &HashMap<String, String>) -> Vec<(String, String)> {
    or_warn(env_file(env), "local-sccache: which file names the shared store is not known")
        .and_then(|f| look::text(&f))
        .map(|t| parse_env_settings(&t))
        .unwrap_or_default()
}

/// Reads the credentials: the key file first (the machine's declared key: `~/.config/paddock/sccache-s3.env`; a file that group or others
/// can read is refused, it holds a secret), and only when it holds none the caller's `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY` (for
/// example exported from the macOS keychain: `security find-generic-password -s paddock-sccache-s3 -w`). A stray `AWS_*` in the
/// caller's shell, another project's login, never outranks the file ([`Creds::env_ignored`]).
pub fn read_creds(env: &HashMap<String, String>) -> Result<Creds, String> {
    let from_env: Vec<(String, String)> = ["AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY"]
        .iter()
        .filter_map(|k| env.get(*k).filter(|v| !v.is_empty()).map(|v| (k.to_string(), v.clone())))
        .collect();
    let from_env = Creds {
        pairs: from_env,
        env_ignored: false,
    };
    let file = env_file(env)?;
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(from_env),
        Err(e) => return Err(format!("cannot read the credentials file {}: {e}", file.display())),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).map_err(|e| e.to_string())?.permissions().mode();
        if mode & 0o077 != 0 {
            return Err(format!(
                "the credentials file {} is readable by others (mode {:o}); run `chmod 600` on it",
                file.display(),
                mode & 0o777
            ));
        }
    }
    let from_file = Creds {
        pairs: parse_env_file(&text),
        env_ignored: !from_env.pairs.is_empty(),
    };
    Ok(if from_file.status() == "configured" { from_file } else { from_env })
}

/// Why most callers here ask for the tool cache.
const TELLS_OURS: For = For::Reading("whether a running server is a program of ours");

/// The folder that holds every release of sccache this tool installed: a server that runs a program below it is ours.
fn tools_folder(env: &HashMap<String, String>) -> Result<PathBuf, String> {
    Ok(tool_cache::home(TELLS_OURS, env)?.join("tools").join("sccache"))
}

/// The folder the server runs in, uses as its temporary folder and writes its error log in: `<tool cache>/sccache-run`, tool-owned and
/// never deleted by a job. A server that inherits the starter's `TMPDIR` (a job's or an agent's scratch folder) outlives it, and every
/// later build fails once that folder is gone (measured in review of 872ab6743). It is short on purpose: macOS caps a socket path at
/// 104 bytes and a long `PADDOCK_DEV_HOME` below the old `tools/sccache/<version>/run` could pass it.
pub fn run_folder(env: &HashMap<String, String>) -> Result<PathBuf, String> {
    Ok(tool_cache::home(For::Kept(Kept::SccacheRun), env)?.join("sccache-run"))
}

/// Where the server writes its errors (`SCCACHE_ERROR_LOG`), named in every warning (ER-27).
pub fn error_log(run: &Path) -> PathBuf {
    run.join("sccache.log")
}

/// The longest run folder path that leaves room for a socket name under macOS's 104-byte cap.
const SHORT_RUN_PATH: usize = 80;

/// One server's settings, and the calls that start, ask and stop it.
struct Server<'a> {
    bin: &'a Path,
    run: &'a Path,
    backend: &'a Backend,
    creds: Option<&'a Creds>,
    /// `SCCACHE_LOG`: the caller's, else `warn`.
    log_level: String,
    /// [`basedir_vars`] for this checkout: the server reads them once, when it starts.
    basedirs: Vec<(String, String)>,
}

impl Server<'_> {
    /// The same settings, asking through `bin`: a running server is asked and stopped with the program it runs, because a client of
    /// another release cannot read its statistics (0.22.0 against a 0.20.1 server: "Mismatch of client/server versions?", exit 2).
    fn via<'b>(&'b self, bin: &'b Path) -> Server<'b> {
        Server {
            bin,
            run: self.run,
            backend: self.backend,
            creds: self.creds,
            log_level: self.log_level.clone(),
            basedirs: self.basedirs.clone(),
        }
    }

    fn call(&self, arg: &str) -> ToolCall {
        let run = self.run.to_string_lossy();
        let c = ToolCall::new(self.bin.to_string_lossy())
            .args([arg])
            .pass(PASS)
            .cwd(self.run.to_path_buf())
            .without("TMPDIR")
            .without("TMP")
            .without("TEMP")
            .env("TMPDIR", run.as_ref())
            .env("TMP", run.as_ref())
            .env("TEMP", run.as_ref())
            .env("SCCACHE_ERROR_LOG", error_log(self.run).to_string_lossy())
            .env("SCCACHE_LOG", self.log_level.as_str());
        let creds = self.creds.map(Creds::pairs).unwrap_or_default();
        server_env(
            c,
            &[self.backend.vars(), self.basedirs.clone()].concat(),
            matches!(self.backend, Backend::S3(_) | Backend::Tiered { .. }),
            IdleEnd::Never,
            creds,
        )
    }

    /// What the server answers, with `limit` for each question instead of the usual one.
    fn ask(&self, env: &HashMap<String, String>, limit: Option<Duration>) -> Answer {
        sccache_answer::ask(|more| {
            let call = self.call(sccache_answer::QUESTION).args(more);
            // clock: matter — only the cache is left out
            limit.map_or(call.clone(), |l| call.timeout(l)).run(env, &mut std::io::sink())
        })
    }
}

/// The one place a sccache server gets its environment (ER-22, rule 55: the agents' local server and CI's setup-rust both start
/// through it): `settings` (what the server runs with), [`survival_vars`], and the credentials in `creds`, which only the server gets
/// and the logged command masks. `s3` turns the metadata lookup off, `end` says when it ends without work.
pub(crate) fn server_env(mut c: ToolCall, settings: &[(String, String)], s3: bool, end: IdleEnd, creds: &[(String, String)]) -> ToolCall {
    for (k, v) in CLIENT_ENV {
        c = c.env(k, v);
    }
    for (k, v) in settings {
        c = c.env(k.as_str(), v.as_str());
    }
    for (k, v) in survival_vars(s3, end) {
        c = c.env(k.as_str(), v.as_str());
    }
    for (k, v) in creds {
        c = c.env(k.as_str(), v.as_str()).secret(v.as_str());
    }
    c
}

/// Starts the server, on this machine and in CI: the only way this tool does. It is called before a step and never by one, so the server
/// stands in no step's group or job, and a [`ToolCall`] hands on no mark of who started it: a step's end needs no list of what to spare.
/// CI hands on one mark, the runner's: a job's own server ends with its job.
/// The server outlives its starter and would hold a pipe of it open, so what the start prints goes to `log`, which is gone afterwards.
/// `call` gives the program with [`server_env`] and one argument; `run` runs it.
pub fn start_server(
    call: impl FnOnce(&str) -> ToolCall,
    log: &Path,
    run: impl FnOnce(&ToolCall) -> Result<crate::ci_tool::Ran, String>,
) -> Result<crate::ci_tool::Ran, String> {
    let ran = run(&call("--start-server").output(Output::File(log.to_path_buf())));
    look::done_with(log);
    ran
}

/// Before a typed step: starts our server when none listens, and asks one that does with a test compile, as every gate does; one that
/// doesn't answer is passed by for a while ([`probe`]), and a person reads why. A server that a compile starts in the middle of a step is
/// below that step for a moment, and a failed step ends what was seen below it. Where none is installed nothing is said either;
/// [`prepare`] asks none where the cache is declined. A step has one word of it, why the cache is off; what else there is to say about a
/// server that works (other base folders, another release) is left to the gates and to `sccache env`.
pub fn start_before_step(env: &HashMap<String, String>) {
    if declined(env).is_some() {
        return;
    }
    let bin = or_warn(
        install_path(env),
        "local-sccache: whether sccache is installed is not known, so none is asked before this step",
    );
    if bin.is_some_and(|bin| !matches!(there(bin.metadata()), There::No)) {
        say_off(prepare_in(env, Install::ServerOnly, here().as_deref(), &|_| {}));
    }
}

/// The folder this run stands in: its repository gives the server its base folders. Without it a new server gets those of the last one.
fn here() -> Option<PathBuf> {
    or_warn(
        std::env::current_dir(),
        "local-sccache: the current folder is not known, so neither are this repository's worktrees",
    )
}

/// The checkouts a local server should treat as one: exactly this repository's worktrees, the main checkout included
/// (`git worktree list --porcelain` run in `cwd`, so wherever they live on disk), never a sibling folder that is another repository.
/// One server serves every worktree and reads its base folders only when it starts, so [`prepare`] compares this list with the one
/// the server started with and restarts it when a worktree came or went. Sorted: the same set is the same stamp. A folder that is
/// gone is left out, one that cannot be looked at is not. Outside every repository there are none, and none with a warning when git fails:
/// none is never "the server should have no base folders".
pub(crate) fn worktree_roots(cwd: &Path) -> Vec<String> {
    if crate::git::repository_above(cwd).is_none() {
        return Vec::new();
    }
    let list = or_warn(
        crate::worktree::git::worktrees_of(&crate::worktree::git::git_at(cwd)),
        "local-sccache: the worktrees of this repository are not known, so neither are the server's base folders",
    )
    .unwrap_or_default();
    let mut roots: Vec<String> = list.into_iter().filter(|w| w.folder.may_be_a_checkout()).map(|w| w.path).collect();
    roots.sort();
    roots
}

/// The file that records what the server on our port was started with (in its own folder, beside its log).
fn stamp_file(run: &Path) -> PathBuf {
    run.join("start-stamp")
}

/// The base folders of a start stamp's `bases=` line (colon separated), or none.
pub(crate) fn stamp_bases(stamp: &str) -> Vec<&str> {
    stamp
        .lines()
        .find_map(|l| l.strip_prefix("bases="))
        .map_or_else(Vec::new, |b| b.split(':').filter(|x| !x.is_empty()).collect())
}

/// Whether the running server on our port was started with `path` among its base folders: `Some(false)` when its compiles of that worktree
/// keep the full path in the cache key (cold), `None` when nothing says (no stamp: no server of ours, or an older one). The one reader of
/// that question (ER-22); `land` asks it for a slot's first use.
pub fn started_with_base(env: &HashMap<String, String>, path: &Path) -> Option<bool> {
    let run = or_warn(run_folder(env), "local-sccache: what the server was started with is not known")?;
    let stamp = look::text(&stamp_file(&run))?;
    let bases = stamp_bases(&stamp);
    if bases.is_empty() {
        return None;
    }
    let want = path.to_string_lossy();
    Some(bases.iter().any(|b| *b == want || want.starts_with(&format!("{b}/"))))
}

/// What the server reads once at its start and its stats cannot confirm: the base folders and the S3 key prefix.
pub(crate) fn start_stamp(backend: &Backend, basedirs: &[(String, String)]) -> String {
    let bases = basedirs
        .iter()
        .find(|(k, _)| k == "SCCACHE_BASEDIRS")
        .map_or("", |(_, v)| v.as_str());
    let prefix = match backend {
        Backend::Tiered { s3, .. } | Backend::S3(s3) => s3.prefix.as_str(),
        Backend::Local { .. } => "",
    };
    format!("bases={bases}\nprefix={prefix}\n")
}

/// The setup format this tool writes. It lives in its own file ([`format_file`]), never in the stamp: every older `./dev` compares the stamp
/// text as a whole, so a new line in it would make old and new tools restart the server in turns. A recorded format above this one was
/// written by a newer tool: an older tool never replaces what it set up (user decision 634). No file: an older tool's, format 1.
///
/// 3 (sccache 0.22.0, decision 826 of 2026-12-20): an older tool that has the check above (format 2) refuses to restart, and so to put
/// the previous release back over, a server this tool started; a tool without the check (format 1) is only warned about by this one.
/// To go back to an older release, revert only the pin and its checksums, keep format 3 and change the pair test
/// (`the_release_pin_and_the_setup_format_are_one_pair`) to the older release with 3: format 3 is what makes an older tool refuse to
/// replace a server this tool set up, and lowering it would let one put the previous release back unnoticed.
const STAMP_FORMAT: u32 = 3;

/// The file beside the stamp that holds the format of the tool that started the server.
fn format_file(run: &Path) -> PathBuf {
    run.join("start-format")
}

/// Whether the server in `run` was started by a newer tool than this one. A file that is there and gives no number is an error: the server
/// may be a newer tool's then, and nobody stops it on a guess.
pub(crate) fn newer_setup(run: &Path) -> Result<bool, String> {
    let file = format_file(run);
    let not_known = |why: String| {
        format!(
            "whether a newer tool started the server is not known: {} {why}. Next: look at that file; when no checkout is newer than this one, delete it",
            file.display()
        )
    };
    match there(std::fs::read_to_string(&file)) {
        There::No => Ok(false),
        There::NotKnown(e) => Err(not_known(format!("cannot be read: {e}"))),
        There::Yes(text) => match text.trim().parse::<u32>() {
            Ok(format) => Ok(format > STAMP_FORMAT),
            Err(e) => Err(not_known(format!("holds no number: {e}"))),
        },
    }
}

/// The size past which `sccache.log` moves aside before one of our starts (the server holds the file open, so only a start can move it).
const LOG_LIMIT: u64 = 64 * 1024 * 1024;

/// Moves `log` to `<log>.1` (the one old copy, which it replaces) when it is larger than `limit`. One that stays grows on, and a warning
/// says so; one that somebody else moved in between is no fault.
fn rotate_log(log: &Path, limit: u64) {
    let moved = std::fs::metadata(log).and_then(|m| match m.len() > limit {
        true => std::fs::rename(log, format!("{}.1", log.display())),
        false => Ok(()),
    });
    if let There::NotKnown(e) = there(moved) {
        crate::log_text::eline(&format!(
            "::warning::local-sccache: {} is not kept below its limit: {e}",
            log.display()
        ));
    }
}

/// The `Compile requests` counter of `--show-adv-stats`: it moves while something compiles through the server.
fn compile_requests(stats: &str) -> Option<u64> {
    stats
        .lines()
        .find_map(|l| l.trim_start().strip_prefix("Compile requests ").and_then(|r| r.trim().parse().ok()))
}

/// Whether the command line of the listener is a `sccache` binary of this tool's home, in any version folder (`<tools>/<version>/sccache`,
/// as `ps` shows it: the binary, with or without arguments). A longer name (`sccache-other`) or the shim folder is another program.
fn is_our_program(command: &str, tools_sccache: &Path) -> bool {
    let dir = tools_sccache.to_string_lossy();
    let Some(rest) = command.strip_prefix(dir.as_ref()).and_then(|r| r.strip_prefix('/')) else {
        return false;
    };
    let Some((version, binary)) = rest.split_once('/') else {
        return false;
    };
    !version.is_empty()
        && binary
            .strip_prefix("sccache")
            .is_some_and(|after| after.is_empty() || after.starts_with(' '))
}

/// What [`prepare_look`] asks of the machine beyond the sccache binary: tests give fakes, [`prepare_in`] the real ones.
struct Look<'a> {
    /// The command line of the listener on a port.
    program_of: &'a dyn Fn(u16) -> Option<String>,
    /// Whether a server listens.
    listening: &'a dyn Fn(&HashMap<String, String>) -> Listening,
    /// Whether the listener on a port has a child process.
    has_children: &'a dyn Fn(u16) -> bool,
    /// Where the notices and warnings go (the real one prints them to standard error).
    say: &'a dyn Fn(&str),
    /// How long the request counter is watched to tell an idle server from a busy one.
    idle_window: Duration,
    /// The process that listens on a port, by identity (pid and start time).
    listener_id: &'a dyn Fn(u16) -> Option<paddock_proc::ProcessId>,
    /// The times of the compile probe (decision 815 of 2026-12-20).
    limits: probe::Limits,
}

/// Whether a running server of ours is stopped and started again: it is ours (by its stats) and what it started with is not what
/// this call wants (a recorded stamp that differs, or none: an older server, once).
pub(crate) fn must_restart(ours: bool, recorded: Option<&str>, wanted: &str) -> bool {
    ours && recorded != Some(wanted)
}

/// The same backend with another S3 key prefix (the prefix a recorded or an older server was started with); others unchanged.
fn with_prefix(b: &Backend, prefix: &str) -> Backend {
    match b {
        Backend::Tiered { dir, size, s3 } => Backend::Tiered {
            dir: dir.clone(),
            size: size.clone(),
            s3: S3 {
                prefix: prefix.into(),
                ..s3.clone()
            },
        },
        Backend::S3(s3) => Backend::S3(S3 {
            prefix: prefix.into(),
            ..s3.clone()
        }),
        other => other.clone(),
    }
}

/// The folder beside the sccache binary that holds the shim, so the shim can be called `sccache`.
const SHIM_DIR: &str = "shim";

/// The shim's text: a program named `sccache` that runs the real one for everything except an MSVC-target C compile, which it runs
/// directly (`sccache clang-cl ...` becomes `clang-cl ...`).
///
/// Policy (ER-47, the one place that decides it): sccache 0.19 cannot probe `clang-cl` (it reads the `/Users/...` paths of the probe as
/// `/U` options: "Compiler not supported"), and cc-rs puts `RUSTC_WRAPPER` in front of the C compiler whenever its file name is
/// `sccache` (also `cachepot`, `buildcache`, `kache`). cc-rs has no switch for one target and cargo gives every build script
/// `RUSTC_WRAPPER`, so `RUSTC_WRAPPER=sccache` failed every `cargo xwin` lint that compiles C (ring). The shim keeps the name cc-rs
/// wraps, so native C (libsqlite3-sys, aws-lc-sys, zstd-sys, ring) stays cached on macOS and Linux, and sends only the cross
/// `clang-cl` (and `cl`, or any compiler with `--target=...-windows-msvc`) past sccache. A `rustc` call always goes to sccache. The
/// cost: the Windows cross C compiles are not cached. The documented cc-rs range is 1.8 to 1.14 ([`CC_RANGE`]; a test reads every
/// lockfile).
fn shim_text(bin: &Path) -> String {
    let real = bin.display().to_string().replace('\'', r"'\''");
    // The key variables and the client variables of the one list (CI's setup-rust uses the same CLIENT_ENV).
    let key_env: String = CI_KEY_ENV
        .iter()
        .chain(CLIENT_ENV.iter())
        .map(|(k, v)| format!("export {k}={v}; "))
        .collect();
    // A C compile (`sccache cc ...`) gets the client variables too, not the key variables (those are for rustc).
    let client_env: String = CLIENT_ENV.iter().map(|(k, v)| format!("export {k}={v}; ")).collect();
    format!(
        "#!/bin/bash\n\
# Written by `./dev sccache env` (tools/paddock-dev/src/local_sccache.rs, shim_text): sccache for everything but a Windows (MSVC) C compile.\n\
# A compile goes to sccache only when OUR server listens (never sccache's own auto-start, which would run with the caller's\n\
# environment, below the step that compiles). With none up, the launcher recorded by `./dev sccache env` starts ours (one start at a time), and when it is still\n\
# down the compiler runs by itself, so a build never fails because of the cache. The start lock holds its starter's pid: a lock whose\n\
# starter is gone is taken at once, a live starter keeps it whatever its age, and one without a pid goes after two minutes.\n\
# Known limits (all small, none worth more machinery): `kill -0` fails also for a live process of another account, which reads as dead,\n\
# right here because the folder is in the user's home and its starter is this user's; a pid that another process reused after its\n\
# starter died keeps the lock until that process ends, and every compile meanwhile runs plain rustc, so the first compile that finds\n\
# the lock over two minutes old says once, naming the pid; two takers of a dead lock (one can remove the lock the other just made)\n\
# may start the launcher twice, which is harmless (\"Address in use\" is handled).\n\
# PADDOCK_SCCACHE=off bypasses the cache here too, and so does a file of this server's port that the tool writes when the server did not\n\
# answer a test compile (a stuck or very slow server still accepts connections, which `up` cannot tell): valid for {bypass} minutes, a file\n\
# dated in the future counts as none, and one line says so per window (decision 815 of 2026-12-20).\n\
port=${{SCCACHE_SERVER_PORT:-4226}}\n\
run=\"${{0%/*}}/../../../../../sccache-run\"\n\
# cargo's first calls (`rustc -vV`, `--print ...`) drop stderr: what is to be said waits for a compile.\n\
probing() {{ for a in \"$@\"; do case \"$a\" in -vV|--print|--print=*) return 0 ;; esac; done; return 1; }}\n\
# No `dirname`, `basename` or `find` per compile unless a bypass file exists (measured: 25 ms against 9 ms a call).\n\
fresh=\n\
if [ -e \"$run/bypass-$port\" ]; then fresh=$(find \"$run/bypass-$port\" -maxdepth 0 -mmin -{bypass} ! -newermt now 2>/dev/null); fi\n\
if [ \"${{PADDOCK_SCCACHE:-}}\" = off ] || [ -n \"$fresh\" ]; then\n\
  if [ -n \"$fresh\" ] && ! probing \"$@\" && [ ! -e \"$run/bypass-$port.said\" ]; then : >\"$run/bypass-$port.said\" 2>/dev/null && echo \"sccache shim: the cache server on port $port did not answer a test compile; compiles run without the cache for up to {bypass} minutes (or until \\`./dev sccache restart\\`)\" >&2; fi\n\
  exec \"$@\"\n\
fi\n\
vars=c\n\
case \"${{1##*/}}\" in\n\
  rustc | rustc.exe) vars=rustc ;;\n\
  clang-cl | clang-cl.exe | cl | cl.exe) exec \"$@\" ;;\n\
  # An option of sccache itself (`--show-stats`) is no compile.\n\
  -*) exec '{real}' \"$@\" ;;\n\
  *) for a in \"$@\"; do case \"$a\" in --target=*-windows-msvc) exec \"$@\" ;; esac; done ;;\n\
esac\n\
up() {{ (exec 3<>/dev/tcp/127.0.0.1/\"$port\") 2>/dev/null; }}\n\
# Says why no server came up, once in {bypass} minutes.\n\
said=\"$run/down-$port.said\"\n\
tell() {{\n\
  why=$1; shift\n\
  if probing \"$@\" || [ -n \"$(find \"$said\" -maxdepth 0 -mmin -{bypass} ! -newermt now 2>/dev/null)\" ]; then return; fi\n\
  : 2>/dev/null >\"$said\"; echo \"sccache shim: no cache server listens on port $port and none could be started ($why); compiles run without the cache. Next: run \\`./dev sccache restart\\`, in the main checkout when this goes on\" >&2\n\
}}\n\
if ! up; then\n\
  dev=$(cat \"$run/launcher\" 2>/dev/null)\n\
  own=\"${{0%/*}}/../launch\"\n\
  if [ -x \"$own\" ]; then dev=$own; fi\n\
  lock=\"$run/start.lock\"\n\
  if [ -f \"$lock/pid\" ]; then\n\
    kill -0 \"$(cat \"$lock/pid\" 2>/dev/null)\" 2>/dev/null || {{ rm -f \"$lock/pid\" \"$lock/said\"; rmdir \"$lock\" 2>/dev/null; }}\n\
  else\n\
    find \"$lock\" -maxdepth 0 -mmin +2 -exec rmdir {{}} \\; 2>/dev/null\n\
  fi\n\
  if [ -x \"$dev\" ] && mkdir \"$lock\" 2>/dev/null; then\n\
    echo \"$$\" >\"$lock/pid.$$\" && mv \"$lock/pid.$$\" \"$lock/pid\"\n\
    \"$dev\" sccache env >/dev/null 2>\"$run/start.out\" </dev/null\n\
    why=$(grep . \"$run/start.out\" 2>/dev/null | tail -n 1)\n\
    rm -f \"$lock/pid\" \"$lock/pid.$$\" \"$lock/said\"; rmdir \"$lock\" 2>/dev/null\n\
    if up; then rm -f \"$said\"; else tell \"${{why:-the launcher gave no reason}}\" \"$@\"; exec \"$@\"; fi\n\
  elif [ -f \"$lock/pid\" ] && [ ! -e \"$lock/said\" ] && [ -n \"$(find \"$lock\" -maxdepth 0 -mmin +2 2>/dev/null)\" ]; then\n\
    : >\"$lock/said\" && echo \"sccache shim: the cache server start lock has been held for over 2 minutes by pid $(cat \"$lock/pid\" 2>/dev/null); compiles run uncached until it ends\" >&2\n\
  elif [ ! -x \"$dev\" ]; then tell 'there is no launcher' \"$@\"; exec \"$@\"\n\
  fi\n\
  up || exec \"$@\"\n\
fi\n\
if [ \"$vars\" = rustc ]; then {key_env}exec '{real}' \"$@\"; fi\n\
{client_env}exec '{real}' \"$@\"\n",
        bypass = probe::BYPASS_MINUTES
    )
}

/// The cc-rs versions whose source was read for the shim policy, as (major, minor) bounds: 1.8 to 1.14. Read last in 1.14.0 against 1.11.1 on
/// 31 December 2026: the wrapper is found by the same function (`rustc_wrapper_fallback`, the same four names), still stands before the compiler
/// and all its arguments (`Tool::to_command`), and clang still gets `--target=`. New is only that a probe for a flag runs without the wrapper.
pub const CC_RANGE: ((u64, u64), (u64, u64)) = ((1, 8), (1, 14));

/// Where the shim is on Unix ([`shim_at`]); on any other OS it is the binary itself (the local sccache is Unix only).
fn shim_for(bin: &Path, unix: bool) -> PathBuf {
    if unix { shim_at(bin, &shim_text(bin)) } else { bin.to_path_buf() }
}

/// The place of the shim with this `text`: `<bin dir>/<key of the text>/shim/sccache`. A branch that changes the text writes a file of its
/// own, so it never takes the shim from the worktrees that expect the other one.
fn shim_at(bin: &Path, text: &str) -> PathBuf {
    let key: String = Sha256::digest(text.as_bytes()).iter().take(6).map(|b| format!("{b:02x}")).collect();
    bin.with_file_name(key).join(SHIM_DIR).join("sccache")
}

/// The launcher copy that belongs to this tool's shim, beside the shim's folder ([`record_own_launch`]).
fn launch_for(bin: &Path) -> PathBuf {
    let shim = rustc_wrapper_for(bin);
    let folder = if shim == bin {
        bin.parent()
    } else {
        shim.parent().and_then(Path::parent)
    };
    folder.unwrap_or(Path::new("")).join("launch")
}

/// What `RUSTC_WRAPPER` names on this OS.
fn rustc_wrapper_for(bin: &Path) -> PathBuf {
    shim_for(bin, cfg!(unix))
}

/// Writes the shim at install time (`Install::OnDemand`); the same content is left alone.
fn write_shim(bin: &Path) -> std::io::Result<()> {
    let target = rustc_wrapper_for(bin);
    if target == bin {
        return Ok(());
    }
    let text = shim_text(bin);
    // conformance: dropped-error — one that can't be read is written anew, and that says when it fails
    if std::fs::read_to_string(&target).is_ok_and(|t| t == text) {
        return Ok(());
    }
    Ok(paddock_env::write_atomic_created(&target, text.as_bytes(), &mut |tmp| {
        let f = std::fs::OpenOptions::new().write(true).create_new(true).open(tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(0o755))?;
        }
        Ok(f)
    })?)
}

/// The program the shim runs, as `<launcher> sccache env`, to start our server when none listens: the primary checkout's `./dev` script
/// (it picks the binary for its own hash by itself). Not this run's binary: that is a held hard link removed when the run ends. `None`
/// when `from` is no repository or the script is not there, and with a warning when git fails.
pub(crate) fn launcher_for(from: &Path) -> Option<PathBuf> {
    crate::git::repository_above(from)?;
    let primary = or_warn(
        crate::worktree::git::Repo::discover(from),
        "local-sccache: the main checkout is not known, so its `./dev` is not recorded as the launcher",
    )?
    .primary;
    let dev = primary.join("dev");
    // One that cannot be looked at is not recorded: what was recorded before stays.
    matches!(there(dev.metadata()), There::Yes(m) if m.is_file()).then_some(dev)
}

/// Puts a copy of the running tool beside this tool's shim (`<tools>/sccache/<version>/<key of the shim>/launch`) so that the shim starts
/// its own server through the tool that pins it, never through whichever checkout is the primary one (that checkout can be thousands of
/// commits behind and pin an older sccache: after a reboot it would start the old release again). Returns the path and whether a copy
/// was written. A copy is made when none is there, or its size differs, or `exe` is newer; it is written beside under another name and
/// renamed over, so a shim running it keeps its inode (rule 112: a program that runs is never rewritten in place). The copy is one
/// file per text of the shim. [`prepare`] makes only a missing one; `restart` replaces it, in the main checkout only when every worktree
/// uses it ([`put_launch_right`]), and it leaves with the release folder; declared in docs/kept-folders.toml (`sccache-launcher`). Not a hard link on macOS (rule 112): the same copy `tool_cache` makes for a hold.
pub(crate) fn record_own_launch(bin: &Path, exe: &Path) -> std::io::Result<(PathBuf, bool)> {
    let dest = launch_for(bin);
    let want = std::fs::metadata(exe)?;
    let from = want.modified()?;
    // conformance: dropped-error — a copy that can't be looked at is made anew, and that says when it fails
    let current = std::fs::metadata(&dest).is_ok_and(|have| have.len() == want.len() && have.modified().is_ok_and(|made| made >= from));
    if current {
        return Ok((dest, false));
    }
    // A temporary name of its own per write, renamed over the target (never rewritten in place: rule 112, rule 55).
    let bytes = std::fs::read(exe)?;
    paddock_env::write_atomic_created(&dest, &bytes, &mut |tmp| {
        let f = std::fs::OpenOptions::new().write(true).create_new(true).open(tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(0o755))?;
        }
        Ok(f)
    })?;
    Ok((dest, true))
}

/// Makes sure that the shim finds a program to start our server with: a copy of `exe` beside it ([`record_own_launch`]), and in the file
/// `launcher`, which every shim reads when it has no copy, that one or else the primary checkout's `./dev` (`exe` is `None` for a test
/// program). Both are shared, so what is there stays: only `restart` in the main checkout moves them to this tool.
fn keep_a_launcher(bin: &Path, run: &Path, exe: Option<&Path>, cwd: Option<&Path>) {
    let launch = launch_for(bin);
    if matches!(there(launch.metadata()), There::No)
        && let Some(exe) = exe
    {
        match record_own_launch(bin, exe) {
            Ok(_) => eprintln!("local-sccache: the launcher for this tool's shim is {}", launch.display()),
            Err(e) => eprintln!(
                "::warning::local-sccache: the launcher {} could not be made: {e}. Next: make its folder writable and run `./dev sccache env` again",
                launch.display()
            ),
        }
    }
    let named = match there(std::fs::read_to_string(run.join("launcher"))) {
        There::Yes(named) => named,
        There::No => String::new(),
        There::NotKnown(e) => {
            crate::log_text::eline(&format!(
                "::warning::local-sccache: which launcher every shim uses is not known, so it stays: {} cannot be read: {e}",
                run.join("launcher").display()
            ));
            return;
        }
    };
    // One that cannot be looked at may be there: it stays, and the shim that runs it says why it cannot.
    if !named.trim().is_empty() && !matches!(there(Path::new(named.trim()).metadata()), There::No) {
        return;
    }
    if matches!(there(launch.metadata()), There::Yes(m) if m.is_file()) {
        write_launcher(run, &launch);
    } else if let Some(cwd) = cwd {
        record_launcher(run, cwd);
    }
}

/// Records [`launcher_for`] in the run folder for the shim; returns whether one was written (nothing is written, and an older file stays,
/// when there is none).
pub(crate) fn record_launcher(run: &Path, from: &Path) -> bool {
    launcher_for(from).is_some_and(|dev| write_launcher(run, &dev))
}

/// Names `program` in the file `launcher`; whether it could be written, and a warning when not.
fn write_launcher(run: &Path, program: &Path) -> bool {
    let not_known = format!(
        "local-sccache: {} is not recorded as the launcher, so a shim without a copy of its own starts no server",
        program.display()
    );
    or_warn(std::fs::write(run.join("launcher"), program.display().to_string()), &not_known).is_some()
}

/// When [`ensure_machine_config`] may name another wrapper than the one the file names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    /// Only when the named one is gone: the file is shared, and the caller may be a branch that never lands.
    WhenBroken,
    /// Always: `./dev sccache restart` in the main checkout, the one command that moves the machine to this tool's release.
    Always,
}

/// What [`ensure_machine_config`] found or did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachineConfig {
    /// The file was made or updated (it is this tool's own).
    Written,
    /// The file already says this.
    Current,
    /// The file names this other wrapper, which is there and stays.
    Other(PathBuf),
    /// A file of somebody else's is there; it is not touched.
    Foreign,
}

/// The first line of the file [`ensure_machine_config`] owns.
const MACHINE_CONFIG_MARK: &str = "# Written by `./dev sccache env` (local_sccache::ensure_machine_config); remove the file to stop.";

/// Puts `[build] rustc-wrapper = <shim>` into `<worktree root>/.cargo/config.toml`. Cargo reads the `.cargo/config.toml` of every folder
/// above where it runs, so every cargo of every worktree, in any shell (an agent's fresh shell too, where `eval "$(./dev sccache env)"` is
/// never run), uses the shim; the environment's `RUSTC_WRAPPER` still wins (cargo's rule, so CI's own is untouched, and CI's checkouts
/// are not below this root). It is the machine's file, not the repository's: Windows cannot start an extensionless script as
/// `build.rustc-wrapper`. A file that is not this tool's (no first-line mark) is left alone.
///
/// # Errors
///
/// The file or its folder cannot be written.
pub fn ensure_machine_config(root: &Path, shim: &Path, allowed: Move) -> std::io::Result<MachineConfig> {
    let file = root.join(".cargo").join("config.toml");
    let text = format!("{MACHINE_CONFIG_MARK}\n[build]\nrustc-wrapper = {:?}\n", shim.display().to_string());
    match std::fs::read_to_string(&file) {
        Ok(t) if t == text => return Ok(MachineConfig::Current),
        Ok(t) if !t.starts_with(MACHINE_CONFIG_MARK) => return Ok(MachineConfig::Foreign),
        Ok(t) if allowed == Move::WhenBroken => {
            // Only "it is not there" makes it broken; one that can't be looked at stays (ER-33).
            if let Some(named) = wrapper_named_in(&t).filter(|p| !matches!(there(p.metadata()), There::No)) {
                return Ok(MachineConfig::Other(named));
            }
        }
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    std::fs::create_dir_all(root.join(".cargo"))?;
    paddock_env::write_atomic_created(&file, text.as_bytes(), &mut |tmp| {
        std::fs::OpenOptions::new().write(true).create_new(true).open(tmp)
    })?;
    Ok(MachineConfig::Written)
}

/// The wrapper that the text of the machine file names.
fn wrapper_named_in(text: &str) -> Option<PathBuf> {
    // A file of ours that is no TOML names no wrapper that works, and it is written anew
    let config: toml::Table = text.parse().ok()?;
    Some(PathBuf::from(config.get("build")?.get("rustc-wrapper")?.as_str()?))
}

/// What a person reads when the machine file has no place: no worktree root is set, or `unknown` says why that can't be told.
fn no_machine_config(unknown: Option<&str>) -> String {
    match unknown {
        None => "::notice::local-sccache: no worktree root is set (git config paddock.worktreeRoot), so a bare cargo in a fresh shell is not wrapped; run `eval \"$(./dev sccache env)\"` in the shell that builds".into(),
        Some(why) => format!(
            "::warning::local-sccache: {why}, so whether a bare cargo in a fresh shell is wrapped is not known. Next: put that right and run `./dev sccache env` again"
        ),
    }
}

/// Writes the machine file for a ready wrapper and says so (one line; a failure is a warning with its next step, never a stop).
pub fn say_machine_config(env: &HashMap<String, String>, ready: &Ready) {
    let Some(shim) = ready.vars.iter().find(|(k, _)| k == "RUSTC_WRAPPER").map(|(_, v)| PathBuf::from(v)) else {
        return;
    };
    let root = match machine_config_root(env).map_err(Some).and_then(|root| root.ok_or(None)) {
        Ok(root) => root,
        Err(why) => {
            eprintln!("{}", no_machine_config(why.as_deref()));
            return;
        }
    };
    match ensure_machine_config(&root, &shim, Move::WhenBroken) {
        Ok(MachineConfig::Written) => eprintln!(
            "local-sccache: every cargo below {} now uses the wrapper ({}/.cargo/config.toml); an explicit RUSTC_WRAPPER still wins",
            root.display(),
            root.display()
        ),
        Ok(MachineConfig::Current) => {}
        Ok(MachineConfig::Other(named)) => eprintln!(
            "::notice::local-sccache: a bare cargo below {} goes on with the wrapper {}, which other worktrees use too; this tool's own builds use {}. Next: nothing, or `./dev sccache restart` from the main checkout once this wrapper has landed",
            root.display(),
            named.display(),
            shim.display()
        ),
        Ok(MachineConfig::Foreign) => eprintln!(
            "::warning::local-sccache: {}/.cargo/config.toml is not this tool's, so it is not changed. Next: add `[build] rustc-wrapper = \"{}\"` to it, or move it",
            root.display(),
            shim.display()
        ),
        Err(e) => eprintln!("::warning::local-sccache: cannot write {}/.cargo/config.toml: {e}", root.display()),
    }
}

/// The worktree root the machine file goes to: `git config paddock.worktreeRoot` of the repository the caller is in, else
/// `PADDOCK_WORKTREE_ROOT` ([`crate::worktree::ops::root_setting`]); `None` when neither is set, or outside every repository.
///
/// # Errors
/// The current folder, the repository or git's configuration cannot be read.
fn machine_config_root(env: &HashMap<String, String>) -> Result<Option<PathBuf>, String> {
    let cwd = std::env::current_dir().map_err(|e| format!("the current folder is not known ({e})"))?;
    if crate::git::repository_above(&cwd).is_none() {
        return Ok(None);
    }
    let repo = crate::worktree::git::Repo::discover(&cwd).map_err(|e| format!("the repository is not known ({e})"))?;
    crate::worktree::ops::root_setting(
        For::NothingKept("the machine file with the compiler wrapper, one small file that each start writes again"),
        &repo,
        &|k: &str| env.get(k).cloned(),
    )
    .map_err(|e| format!("the worktree root is not known ({})", e.message))
}

/// A gate's path (`Install::Never`) writes nothing (ER-45): a missing or stale shim is a reason with its next step.
fn check_shim(bin: &Path) -> Result<(), String> {
    let target = rustc_wrapper_for(bin);
    if target == bin {
        return Ok(());
    }
    let state = match there(std::fs::read_to_string(&target)) {
        There::Yes(text) if text == shim_text(bin) => return Ok(()),
        There::Yes(_) | There::No => "is missing or out of date".to_string(),
        There::NotKnown(e) => format!("cannot be read: {e}"),
    };
    Err(format!(
        "the sccache shim {} {state}. Next: run `./dev sccache env` once on this machine (it writes the shim)",
        target.display()
    ))
}

/// The variables a build gets: the wrapper, the settings the server runs with and the two that keep a server a build starts itself
/// from replacing ours or hanging (never a credential).
fn ready_vars(bin: &Path, backend: &Backend, basedirs: &[(String, String)]) -> Vec<(String, String)> {
    let mut vars = vec![("RUSTC_WRAPPER".to_string(), rustc_wrapper_for(bin).display().to_string())];
    vars.extend(backend.build_vars());
    vars.extend(basedirs.iter().cloned());
    vars.extend(CLIENT_ENV.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())));
    let s3 = matches!(backend, Backend::S3(_) | Backend::Tiered { .. });
    vars.extend(survival_vars(s3, IdleEnd::Never));
    vars
}

/// `--start-server` on a port that already has a server (the next agent's or the Mac runner's) fails with "Address in use": that is
/// a running server, and what it answers decides whether it is ours.
pub fn already_running(ran: &crate::ci_tool::Ran) -> bool {
    !ran.success && ran.stderr.contains("Address in use")
}

/// The release that the program `bin` says it is; `Err` says why it names none.
fn version_of(bin: &Path, env: &HashMap<String, String>) -> Result<String, String> {
    let ran = ToolCall::new(bin.to_string_lossy())
        .args(["--version"])
        .run(env, &mut std::io::sink())?;
    let text = ran.stdout?;
    let word = text.split_whitespace().nth(1);
    word.map(str::to_string)
        .ok_or_else(|| format!("`{} --version` ended ({}) and names no release", bin.display(), ran.how))
}

/// Downloads and installs the pinned release into `bin` after checking its SHA-256 (`base` is the release URL base: tests pass a
/// `file://` folder). The archive is unpacked in a folder of its own and the binary is renamed into place whole.
pub fn install_from(bin: &Path, base: &str, target: &str, ext: &str, sha256: &str, env: &HashMap<String, String>) -> Result<(), String> {
    if ext != "tar.gz" {
        return Err(format!(
            "the pinned release for this OS is a .{ext}, which the local install does not unpack yet"
        ));
    }
    let beside = bin.parent().ok_or("the install path has no folder")?;
    let work = paddock_env::new_folder(beside, ".dl-").map_err(|e| format!("cannot make a folder in {}: {e}", beside.display()))?;
    // The owner record lets `safe_remove` prove the folder is ours, so the removal at the end is allowed (and never silently refused).
    crate::disk::record::write(
        &work,
        &crate::disk::record::Record::new(crate::disk::record::Kind::Build, "dev:sccache-install"),
    )?;
    let parent = work.parent().map(Path::to_path_buf).unwrap_or_default();
    let done = (|| {
        let name = format!("sccache-v{SCCACHE_VERSION}-{target}");
        let archive = work.join(format!("{name}.{ext}"));
        let url = format!("{base}/v{SCCACHE_VERSION}/{name}.{ext}");
        let curl = ToolCall::new("curl").args(["-fsSL"]).pass(NETWORK_ENV.iter().copied());
        crate::download::fetch(
            env,
            &curl,
            &url,
            &archive,
            &mut crate::wait::SystemClock::new(),
            &mut std::io::stderr(),
        )
        .map_err(|e| match e {
            crate::download::Failed::Tries { how, stderr, tries, .. } => {
                format!(
                    "download of {url} failed ({how}, after {tries} {}): {}",
                    if tries == 1 { "try" } else { "tries" },
                    stderr.trim()
                )
            }
            crate::download::Failed::Start(e) => e,
        })?;
        let got = sha256_file(&archive).map_err(|e| format!("cannot read the download: {e}"))?;
        if got != sha256 {
            return Err(format!(
                "checksum mismatch for {name}.{ext} (got {got}, pinned {sha256}); the download is not used"
            ));
        }
        let tar = ToolCall::new("tar")
            .args(["-xzf", &archive.to_string_lossy(), "-C", &work.to_string_lossy()])
            .run(env, &mut std::io::sink())?;
        if !tar.success {
            return Err(format!("cannot unpack the download ({}): {}", tar.how, tail(&tar.stderr, 3).trim()));
        }
        let from = work.join(&name).join(tool_cache::exe("sccache"));
        let part = bin.with_extension(format!("part.{}", std::process::id()));
        std::fs::copy(&from, &part).map_err(|e| format!("cannot copy {}: {e}", from.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
        }
        std::fs::rename(&part, bin).map_err(|e| {
            look::done_with(&part);
            format!("cannot put sccache into {}: {e}", bin.display())
        })
    })();
    // Our own unique folder, made above: nothing else is removed (ER-14).
    if let Err(why) = crate::safe_remove::remove(&work, std::slice::from_ref(&parent)) {
        eprintln!(
            "::warning::local-sccache: the download folder {} was not removed: {why}. Next: delete it by hand",
            work.display()
        );
    }
    done
}

/// Installs the pinned release for this machine when it is not there, and returns the binary.
fn ensure_binary(env: &HashMap<String, String>, install: Install) -> Result<PathBuf, String> {
    let bin = install_path(env)?;
    let state = if matches!(there(bin.metadata()), There::No) {
        format!("it is not installed at {}", bin.display())
    } else {
        match version_of(&bin, env) {
            Ok(v) if v == SCCACHE_VERSION => return Ok(bin),
            Ok(v) => format!("{} says it is {v}", bin.display()),
            Err(why) => format!("{} does not say which release it is: {why}", bin.display()),
        }
    };
    if install != Install::OnDemand {
        return Err(format!(
            "{state}. Next: run `./dev sccache env` once on this machine (it installs the pinned release)"
        ));
    }
    eprintln!("local-sccache: {state}, so sccache {SCCACHE_VERSION} is installed now");
    let os = match std::env::consts::OS {
        "macos" => "macOS",
        "linux" => "Linux",
        "windows" => "Windows",
        other => other,
    };
    let arch = std::env::consts::ARCH;
    let pin = pin_for(os, arch).ok_or_else(|| format!("there is no pinned sccache {SCCACHE_VERSION} for {os} {arch}"))?;
    std::fs::create_dir_all(bin.parent().unwrap_or(Path::new("."))).map_err(|e| format!("cannot make the tool folder: {e}"))?;
    let base = env
        .get(PADDOCK_SCCACHE_RELEASES.name)
        .cloned()
        .unwrap_or_else(|| "https://github.com/mozilla/sccache/releases/download".into());
    install_from(&bin, &base, pin.target, pin.ext, pin.sha256, env)?;
    match version_of(&bin, env) {
        Ok(v) if v == SCCACHE_VERSION => Ok(bin),
        Ok(v) => Err(format!("the installed sccache says it is {v}, not {SCCACHE_VERSION}")),
        Err(why) => Err(format!("the installed sccache does not say which release it is: {why}")),
    }
}

/// Makes the wrapper ready: the pinned binary, one server on the default port for the chosen backend (started when none runs). Never
/// fails a build: every problem is an [`Outcome::Off`] with its cause and next step.
pub fn prepare(env: &HashMap<String, String>, install: Install) -> Outcome {
    prepare_in(env, install, here().as_deref(), &|l| eprintln!("{l}"))
}

/// [`prepare`] for the repository `cwd` is in: its worktrees are the server's base folders. The tests pass a folder of their own,
/// so no test reads the machine's real worktree list (ER-14, ER-46).
fn prepare_in(env: &HashMap<String, String>, install: Install, cwd: Option<&Path>, say: &dyn Fn(&str)) -> Outcome {
    let real = listener_command;
    let kids = listener_has_children;
    prepare_look(
        env,
        install,
        cwd,
        &Look {
            program_of: &real,
            listening: &listening,
            has_children: &kids,
            say,
            idle_window: Duration::from_secs(1),
            listener_id: &probe::listener_id,
            limits: probe::Limits::real(),
        },
    )
}

fn prepare_look(env: &HashMap<String, String>, install: Install, cwd: Option<&Path>, look: &Look<'_>) -> Outcome {
    if let Some(why) = declined(env) {
        return off(why, false);
    }
    let started = std::time::Instant::now();
    let (backend, fallback) = match choose(env, &|s3| s3_alive(s3, env)) {
        Ok(b) => b,
        Err(e) => {
            return off(
                format!("{e}. Next: fix the PADDOCK_SCCACHE_* settings (docs/dev-setup.md, \"Local sccache\")"),
                true,
            );
        }
    };
    if let Some(f) = &fallback {
        (look.say)(&format!(
            "::{}::local-sccache: the shared S3 cache is not used: {}; this build uses the local disk cache only. Next: docs/dev-setup.md, \"Local sccache\"",
            if f.warn { "warning" } else { "notice" },
            f.why
        ));
    }
    let creds = match &backend {
        Backend::S3(_) | Backend::Tiered { .. } => match read_creds(env) {
            Ok(c) if c.status() == "configured" => {
                if c.env_ignored() {
                    eprintln!(
                        "::notice::local-sccache: AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY in your environment are ignored for sccache; the key file's keys are used (docs/dev-setup.md, \"Local sccache\")"
                    );
                }
                Some(c)
            }
            Ok(_) => {
                return off(
                    "the S3 credentials are missing (AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY in the environment or in ~/.config/paddock/sccache-s3.env). Next: see docs/dev-setup.md, \"Local sccache\", or use PADDOCK_SCCACHE_BACKEND=local".to_string(),
                    true,
                );
            }
            Err(e) => return off(format!("{e}. Next: fix the credentials file"), true),
        },
        Backend::Local { .. } => None,
    };
    let bin = match ensure_binary(env, install) {
        Ok(b) => b,
        Err(e) => {
            return off(
                format!(
                    "sccache {SCCACHE_VERSION} is not available: {e}. Next: `./dev sccache env` installs it (needs a network); PADDOCK_SCCACHE=off silences this"
                ),
                true,
            );
        }
    };
    let (run, tools) = match run_folder(env).and_then(|run| Ok((run, tools_folder(env)?))) {
        Ok(folders) => folders,
        Err(e) => return off(format!("{e}. Next: set PADDOCK_DEV_HOME"), true),
    };
    if let Err(e) = std::fs::create_dir_all(&run) {
        return off(
            format!("cannot make the server's folder {}: {e}. Next: fix PADDOCK_DEV_HOME", run.display()),
            true,
        );
    }
    if let Backend::Local { dir, .. } | Backend::Tiered { dir, .. } = &backend
        && let Err(e) = std::fs::create_dir_all(dir)
    {
        return off(format!("cannot make the cache folder {dir}: {e}. Next: fix SCCACHE_DIR"), true);
    }
    // A bypass of this port that is still fresh: the server did not answer a test compile a moment ago, so this start goes straight to an
    // uncached build instead of waiting for the probe again (decision 815 of 2026-12-20).
    let port_text = server_port(env);
    if let Some(age) = probe::bypass_age(&run, &port_text) {
        probe::event(
            &run,
            "bypass-kept",
            serde_json::json!({ "port": port_text, "age_secs": age.as_secs() }),
        );
        return off(bypass_text(&port_text, Some(age)), true);
    }
    let up = match (look.listening)(env) {
        Listening::Yes => true,
        Listening::No => false,
        Listening::NotKnown(why) => {
            return off(
                format!(
                    "whether a sccache server listens on port {port_text} is not known ({why}), so none is started; this build runs without the cache, the next one asks again"
                ),
                true,
            );
        }
    };
    let log = error_log(&run);
    let mut roots = cwd.map(worktree_roots).unwrap_or_default();
    if roots.is_empty() {
        // Outside every repository (a compile may stand in a crate's own folder), and where git did not say them, this run has none to
        // want: it goes by the last server's, for a new server and for the comparison with the one that runs.
        let last = look::text(&stamp_file(&run)).unwrap_or_default();
        roots = stamp_bases(&last).into_iter().map(String::from).collect();
    }
    let basedirs = basedir_vars(&roots, cfg!(windows));
    let server = Server {
        bin: &bin,
        run: &run,
        backend: &backend,
        creds: creds.as_ref(),
        log_level: env
            .get("SCCACHE_LOG")
            .filter(|l| !l.is_empty())
            .cloned()
            .unwrap_or_else(|| "warn".into()),
        basedirs: basedirs.clone(),
    };
    let where_log = format!("The server's log: {}", log.display());
    let long_path = if run.as_os_str().len() > SHORT_RUN_PATH {
        format!(
            " The server's folder path is {} bytes and macOS caps socket paths at 104 bytes: use a shorter PADDOCK_DEV_HOME.",
            run.as_os_str().len()
        )
    } else {
        String::new()
    };
    // This path only uses the server and starts it when it is absent; it never stops or restarts one (user decision 723: the machine's
    // server has one owner, `./dev sccache restart`). A server that does not match is used as it is, with one warning.
    let stamp = start_stamp(&backend, &basedirs);
    // What the compile probe below needs from this block: a server started by this call is fresh and is not probed.
    let fresh_start: bool;
    'once: {
        let start_log = run.join(format!("start-{}.log", std::process::id()));
        let mut started_here = false;
        // A server already listening is not started again: the start would only fail with "Address in use" and write that to the
        // running server's error log, the log every warning names (247 times in two days, docs/research/2026-11-19-sccache.md).
        let start = if up {
            Ok(crate::ci_tool::Ran {
                success: true,
                code: Some(0),
                how: "already listening".into(),
                gave_up: false,
                stdout: Ok(String::new()),
                stderr: String::new(),
            })
        } else {
            // The server holds its log open, so only one of our starts can move a log that grew past its limit.
            rotate_log(&log, LOG_LIMIT);
            start_server(|arg| server.call(arg), &start_log, |c| c.run(env, &mut std::io::sink())).map(|mut s| {
                started_here = s.success;
                s.success |= already_running(&s);
                s
            })
        };
        fresh_start = started_here;
        if started_here {
            // A fresh server answers for itself: an earlier bypass was about the one it replaces.
            probe::clear_bypass(&run, &port_text);
            // What this server started with, so a later call can tell when the worktree list or the prefix changed.
            or_warn(
                paddock_env::write_atomic(&stamp_file(&run), stamp.as_bytes(), false),
                "local-sccache: what the server started with is not recorded, so later builds may say that it has other settings",
            );
            or_warn(
                paddock_env::write_atomic(&format_file(&run), format!("{STAMP_FORMAT}\n").as_bytes(), false),
                "local-sccache: which tool started the server is not recorded, so an older one may replace it",
            );
        }
        // A server that was already running is asked with the program it runs: a client of another release cannot read its statistics.
        let running_bin = if started_here {
            None
        } else {
            other_release_running(env, look, &bin, &tools)
        };
        let via;
        let asker: &Server<'_> = match &running_bin {
            Some(p) => {
                via = server.via(p);
                &via
            }
            None => &server,
        };
        // A healthy server answers statistics at once; one that answers nothing gets the bypass (decision 815 of 2026-12-20).
        let stats = asker
            .call("--show-adv-stats")
            // clock: matter — only the cache is left out
            .timeout(look.limits.stats)
            .run(env, &mut std::io::sink());
        if !started_here && matches!(&stats, Ok(t) if t.gave_up) {
            // A listener with a child process is compiling: slow statistics are a busy server, not a stuck one (no file for others).
            if let Ok(p) = port_text.parse::<u16>()
                && (look.has_children)(p)
            {
                probe::event(
                    &run,
                    "probe-busy",
                    serde_json::json!({ "port": p, "why": "no answer to statistics, a compile runs" }),
                );
                return off(
                    format!(
                        "the sccache server on port {p} is busy (statistics did not answer in time while a compile runs); this build runs without the cache, the next one asks again"
                    ),
                    true,
                );
            }
            probe::set_bypass(&run, &port_text);
            probe::event(
                &run,
                "bypass",
                serde_json::json!({ "port": port_text, "why": "no answer to statistics" }),
            );
            return off(bypass_text(&port_text, None), true);
        }
        let stats = match (start, stats) {
            (Ok(s), Ok(t)) if s.success && t.success => {
                let again = |more| {
                    // clock: matter — only the cache is left out
                    let call = asker.call(sccache_answer::QUESTION).args(more).timeout(look.limits.stats);
                    call.run(env, &mut std::io::sink())
                };
                match sccache_answer::read(Ok(t), again) {
                    Answer::Numbers(said) => said,
                    Answer::NoServer => {
                        return off(
                            format!("the sccache server is gone: nobody answers on port {port_text}. {where_log}."),
                            true,
                        );
                    }
                    Answer::NotKnown(why) => {
                        return off(format!("what the sccache server says is not known: {why}. {where_log}."), true);
                    }
                }
            }
            (Ok(s), _) if !s.success => {
                return off(
                    format!(
                        "the sccache server did not start ({}): {}. {where_log}.{long_path}",
                        s.how,
                        tail(&s.stderr, 4).trim()
                    ),
                    true,
                );
            }
            (Err(e), _) | (_, Err(e)) => return off(format!("sccache could not be run: {e}. {where_log}."), true),
            _ => {
                return off(
                    format!("the sccache server did not answer `--show-adv-stats`. {where_log}.{long_path}"),
                    true,
                );
            }
        };
        // A server of ours that no longer matches what this run wants is never stopped here (user decision 723): one warning names the
        // mismatch and the explicit command that puts it right.
        // - a plain-disk server on this tool's own folder while this run wants the chain: it was started while the store was down;
        // - a server started with other base folders or another key prefix (a worktree came or went, or the prefix changed).
        let plain_for_chain = matches!(&backend, Backend::Tiered { dir, .. }
            if location(&stats) == Some(format!("Local disk: \"{}\"", crate::ci_setup_rust::plain_of(dir))));
        // `None`: a record that is there and cannot be read is no older server that wrote none, so nothing is compared with it.
        let recorded = or_warn(
            match there(std::fs::read_to_string(stamp_file(&run))) {
                There::Yes(text) => Ok(Some(text)),
                There::No => Ok(None),
                There::NotKnown(e) => Err(e),
            },
            "local-sccache: what the running server was started with is not known, so whether it fits this run is not either",
        );
        let recorded_prefix = recorded
            .as_ref()
            .and_then(Option::as_deref)
            .and_then(|r| r.lines().find_map(|l| l.strip_prefix("prefix=")));
        let ours_by_stats = backend.matches_stats(&stats)
            || recorded_prefix.is_some_and(|p| with_prefix(&backend, p).matches_stats(&stats))
            || with_prefix(&backend, LEGACY_PREFIX).matches_stats(&stats);
        if !started_here && plain_for_chain {
            (look.say)(&mismatch_notice(
                env,
                "it runs the plain local disk (it was started while the shared store was down)",
            ));
        } else if !started_here
            && let Some(recorded) = &recorded
            && must_restart(ours_by_stats, recorded.as_deref(), &stamp)
        {
            (look.say)(&mismatch_notice(
                env,
                "it was started with other base folders or another key prefix (a worktree came or went, or the prefix changed)",
            ));
        }
        // The release the server runs, from the program the listener runs: another one than this tool pins gets one warning too.
        if !started_here
            && let Ok(port_n) = server_port(env).parse::<u16>()
            && let Some(running) = (look.program_of)(port_n).and_then(|c| program_version(&c, &tools))
            && running != SCCACHE_VERSION
        {
            (look.say)(&version_notice(env, &running));
        }
        // An `auto` run that fell back to the disk (the store is down now) keeps a server of ours that already runs the chain: its
        // second level fails soft (`l0`), and stopping it would throw away a working cache.
        let keeps_chain = matches!(&backend, Backend::Local { dir, .. } if fallback.is_some() && chain_on(&stats, dir));
        // A server that runs our own pinned binary is ours whatever its stats say (an older tool started it with other settings and no
        // stamp: the stats cannot tell that from somebody else's sccache with a local disk). Idle, it is stopped and started with these
        // settings; busy, a gate path or a newer setup, it is used as it is, a build is never left uncached for it (user decision 634).
        let port = server_port(env).parse::<u16>().ok();
        let ours_by_program = !backend.matches_stats(&stats)
            && !keeps_chain
            && !plain_for_chain
            && port.and_then(look.program_of).is_some_and(|c| is_our_program(&c, &tools));
        if ours_by_program || plain_for_chain {
            if !plain_for_chain {
                (look.say)(&mismatch_notice(env, "it is ours but runs other settings"));
            }
        } else if !backend.matches_stats(&stats) && !keeps_chain {
            return off(
                format!(
                    "the sccache server on port {} does not use this cache ({}); it is not touched. Next: stop it yourself (`sccache --stop-server`) or leave the wrapper off. {where_log}",
                    server_port(env),
                    backend.describe()
                ),
                true,
            );
        }
        if cache_mode(&stats) != Some("ReadOnly") {
            break 'once;
        }
        if !started_here {
            // Another agent's or the user's server: stopping it would break their caching. Reads still hit, so it is kept.
            eprintln!("{}", already_running_read_only_warning(env, &log));
            break 'once;
        }
        return off(
            format!(
                "the sccache server this call started came up read-only: its startup write check against the cache failed, and sccache 0.19.0 keeps that result for the server's whole life, so no compile would be stored. {where_log}. Next: read the log for the failed write (the bucket, the key's rights, the folder's permissions), fix it, then `./dev sccache restart`"
            ),
            true,
        );
    }
    if !fresh_start && let Ok(p) = port_text.parse::<u16>() {
        // The test compile goes through the client of the release the server runs (a client of another release cannot talk to it).
        let running = other_release_running(env, look, &bin, &tools);
        let via;
        let asker: &Server<'_> = match &running {
            Some(program) => {
                via = server.via(program);
                &via
            }
            None => &server,
        };
        match probe::check(asker, env, look, p, cwd) {
            probe::Checked::Healthy => probe::clear_bypass(&run, &port_text),
            probe::Checked::NotMeasured(why) => {
                probe::event(&run, "probe-not-measured", serde_json::json!({ "port": p, "why": why }));
                (look.say)(&format!(
                    "::warning::local-sccache: the compile probe could not look ({why}); the server on port {p} is used as it is"
                ));
            }
            probe::Checked::Busy => {
                // Work finished between two statistics answers: the server is busy, not stuck. This build only goes uncached; no file is
                // written, so no other build is told anything.
                return off(
                    format!(
                        "the sccache server on port {p} is busy (its test compile waited behind others; finished work moved); this build runs without the cache, the next one asks again"
                    ),
                    true,
                );
            }
            probe::Checked::Unanswered => {
                probe::set_bypass(&run, &port_text);
                probe::event(
                    &run,
                    "bypass",
                    serde_json::json!({ "port": p, "why": "no answer to a test compile" }),
                );
                return off(bypass_text(&port_text, None), true);
            }
        }
    }
    (look.say)(&format!(
        "local-sccache: sccache {SCCACHE_VERSION} on, {}{}, ready in {:.1} s; server log {}",
        backend.describe(),
        creds.as_ref().map_or(String::new(), |c| format!(", credentials {}", c.status())),
        started.elapsed().as_secs_f64(),
        log.display()
    ));
    let shim = match install {
        Install::OnDemand => write_shim(&bin).map_err(|e| {
            format!(
                "the sccache shim {} could not be written: {e}. Next: make the folder writable or remove the file, then run `./dev sccache env` again",
                rustc_wrapper_for(&bin).display()
            )
        }),
        Install::Never => check_shim(&bin),
        Install::ServerOnly => Ok(()),
    };
    if let Err(why) = shim {
        return off(why, true);
    }
    if matches!(install, Install::OnDemand) {
        let exe = or_warn(
            tool_cache::self_exe(),
            "local-sccache: this tool's own program is not known, so no copy of it is made for the shim",
        );
        keep_a_launcher(&bin, &run, exe.as_deref(), cwd);
    }
    Outcome::Ready(Ready {
        vars: ready_vars(&bin, &backend, &basedirs),
        bin,
    })
}

/// The program of a running server of this tool's home when it is not the pinned `bin` (another release): it is asked with its own client.
fn other_release_running(env: &HashMap<String, String>, look: &Look<'_>, bin: &Path, tools: &Path) -> Option<PathBuf> {
    let port_n = server_port(env).parse::<u16>().ok()?;
    (look.program_of)(port_n).and_then(|c| program_path(&c, tools)).filter(|p| p != bin)
}

/// The one warning when the server on `port` did not answer a test compile (`age`: a bypass that is still fresh): this build runs without
/// the cache, and the command a person runs by hand is named.
fn bypass_text(port: &str, age: Option<Duration>) -> String {
    let when = age.map_or_else(
        || "did not answer a test compile".to_string(),
        |a| format!("did not answer a test compile {} s ago", a.as_secs()),
    );
    format!(
        "the sccache server on port {port} {when} (it is stuck, or its shared store is very slow); it is not touched and builds run without the cache for up to {} minutes. Next: run `./dev sccache restart` from the main checkout when it stays so (it waits until nothing compiles; when the server answers nothing at all it names the process, and a person ends it); the server's log and `sccache-run/events.jsonl` say more",
        probe::BYPASS_MINUTES
    )
}

/// The one warning for a server of ours that does not match this run (user decision 723): it is used as it is, this call never stops it,
/// and the next step is the one command that may.
fn mismatch_notice(env: &HashMap<String, String>, why: &str) -> String {
    format!(
        "::warning::local-sccache: the sccache server on port {} does not match this run: {why}. It is used as it is (builds still go through it); this call never stops a server. Next: run `./dev sccache restart` from the main checkout when you can, it waits until nothing compiles.",
        server_port(env)
    )
}

/// Whether nothing compiles through the server right now: the listener has no child process and its request counter did not move over
/// `window`. A counter that cannot be read is not idle (a server is never stopped on a guess, ER-33).
fn idle_now(server: &Server<'_>, env: &HashMap<String, String>, look: &Look<'_>, port: u16) -> Idle {
    if (look.has_children)(port) {
        return Idle::Busy;
    }
    let first = server.ask(env, None);
    std::thread::sleep(look.idle_window);
    match (first, server.ask(env, None)) {
        (Answer::Numbers(a), Answer::Numbers(b)) => match (compile_requests(&a), compile_requests(&b)) {
            (Some(x), Some(y)) if x == y => Idle::Quiet,
            (Some(_), Some(_)) => Idle::Busy,
            _ => Idle::Unreadable(tail(&b, 2)),
        },
        (Answer::NotKnown(why), _) | (_, Answer::NotKnown(why)) => Idle::Unreadable(why),
        (Answer::NoServer, _) | (_, Answer::NoServer) => Idle::Unreadable(format!("nobody answers on port {port}")),
    }
}

/// What [`idle_now`] found. `Unreadable` is its own answer, never "busy": a server whose statistics cannot be read is not known to be
/// compiling, and it is not stopped on a guess either (ER-33).
#[derive(Debug, PartialEq)]
enum Idle {
    Quiet,
    Busy,
    Unreadable(String),
}

/// `./dev sccache restart`: THE ONE place that stops our sccache server (user decision 723: the machine's server has one owner; gates, checks
/// and every other command only use it and start it when it is absent; an audit, `no_other_code_stops_the_server`, bans every other
/// `--stop-server` in this file). It waits until nothing compiles through the server (no child of the listener, the request counter
/// unmoved), at most `max`; still busy then, it says so and leaves the server running. After the stop it waits as long again for the end. Only a server of ours is stopped (the listener runs our
/// pinned binary), and never one a newer tool set up. The server is then started with the current settings.
/// Accepted loss (sccache #2819): with two cache levels a level-2 write in flight can be cancelled by the stop; only a write that finished
/// after the last look can be lost, and its entry is built again at its next miss.
pub fn restart(env: &HashMap<String, String>, max: Duration) -> Result<String, String> {
    let real = listener_command;
    let kids = listener_has_children;
    let say = |l: &str| eprintln!("{l}");
    restart_with_setup(
        env,
        max,
        &Look {
            program_of: &real,
            listening: &listening,
            has_children: &kids,
            say: &say,
            idle_window: Duration::from_secs(1),
            listener_id: &probe::listener_id,
            limits: probe::Limits::real(),
        },
        &setup_of(
            crate::worktree::git::Repo::is_primary(Path::new("."))
                .map_err(|e| format!("git does not say whether this is the main checkout ({e})")),
            tool_cache::self_exe().map_err(|e| format!("this tool's own program is not known ({e})")),
            machine_config_root(env),
            &say,
        ),
    )
}

/// What a restart may move for everybody: all of it in the main checkout, only what is broken in another worktree, whose code may never
/// land, and nothing when one of the three can't be told: which checkout this is, this tool's own program and the worktree root.
fn setup_of(
    primary: Result<bool, String>,
    exe: Result<PathBuf, String>,
    root: Result<Option<PathBuf>, String>,
    say: &dyn Fn(&str),
) -> Setup {
    let known = primary.and_then(|primary| Ok((primary, exe?, root?)));
    match known {
        Ok((primary, exe, root)) => Setup {
            exe: Some(exe),
            root,
            moves: if primary { Move::Always } else { Move::WhenBroken },
        },
        Err(why) => {
            say(&format!(
                "::warning::local-sccache: {why}, so only the server is restarted; the starter and the configuration that every worktree uses stay as they are. Next: put that right and run `./dev sccache restart` again in the main checkout"
            ));
            Setup::nothing()
        }
    }
}

/// What the stop left to judge after the start: who listened before it and what the stop answered.
struct Stopped {
    before: Option<paddock_proc::ProcessId>,
    note: String,
}

/// What `restart` also puts right: the program whose copy the shim starts the server through (`None`: not recorded, as in a test that
/// has no tool to copy) and the worktree root whose `.cargo/config.toml` names the shim (`None`: not checked). Every worktree uses both,
/// so `moves` says when one that works may be replaced.
struct Setup {
    exe: Option<PathBuf>,
    root: Option<PathBuf>,
    moves: Move,
}

impl Setup {
    /// Only the server.
    fn nothing() -> Setup {
        Setup {
            exe: None,
            root: None,
            moves: Move::WhenBroken,
        }
    }
}

#[cfg(all(test, unix))]
fn restart_with(env: &HashMap<String, String>, max: Duration, look: &Look<'_>) -> Result<String, String> {
    restart_with_setup(env, max, look, &Setup::nothing())
}

/// Before the old server is stopped: the shim, this tool's launcher copy, the file `launcher` and the shared configuration are put on
/// this release, so a compile that arrives while the server is down starts the pinned release, never the one a checkout further back
/// pins (private-port run: the old launcher ran in 6 of 6 rounds and the configuration ended on the old shim every time). Outside the main
/// checkout those that work stay ([`Setup`]), and so does the copy that the file `launcher` names; the answer is then `None`, and
/// [`after_start`] has no launcher to look for. A copy that only this worktree's shim uses is replaced: it can be an earlier build.
fn put_launch_right(bin: &Path, run: &Path, setup: &Setup) -> Result<Option<PathBuf>, String> {
    let Some(exe) = &setup.exe else { return Ok(None) };
    write_shim(bin).map_err(|e| format!("the sccache shim could not be written: {e}"))?;
    let for_all = setup.moves == Move::Always;
    let only_ours = match there(std::fs::read_to_string(run.join("launcher"))) {
        There::Yes(named) => Path::new(named.trim()) != launch_for(bin),
        There::No => true,
        // Every shim may use this copy, so it stays; `keep_a_launcher` below says why that is not known.
        There::NotKnown(_) => false,
    };
    if for_all || only_ours {
        record_own_launch(bin, exe).map_err(|e| format!("the launcher copy of {} could not be made: {e}", exe.display()))?;
    }
    let launch = if for_all {
        let launch = launch_for(bin);
        std::fs::write(run.join("launcher"), launch.display().to_string())
            .map_err(|e| format!("the launcher file in {} could not be written: {e}", run.display()))?;
        Some(launch)
    } else {
        keep_a_launcher(bin, run, Some(exe), None);
        None
    };
    if let Some(root) = &setup.root {
        let config = format!("the shared configuration {}/.cargo/config.toml", root.display());
        let checked = or_warn(
            ensure_machine_config(root, &rustc_wrapper_for(bin), setup.moves),
            &format!("local-sccache: {config} could not be checked or put right; it is tried again after the start"),
        );
        if checked == Some(MachineConfig::Written) {
            eprintln!("local-sccache: {config} now names the shim of {SCCACHE_VERSION}");
        }
    }
    Ok(launch)
}

/// After the start: what really holds, never assumed. The program on the port must be this release (a server of another release that
/// took the port in the gap is a failure with its next step, never a success with a warning); the launcher file and the shared
/// configuration are read again and put right when something wrote them in the gap.
fn after_start(
    env: &HashMap<String, String>,
    run: &Path,
    bin: &Path,
    launch: Option<&Path>,
    setup: &Setup,
    look: &Look<'_>,
    stopped: Option<&Stopped>,
) -> Result<Vec<String>, String> {
    let port = server_port(env);
    let tools = tools_folder(env)?;
    let port_n: u16 = port.parse().map_err(|_| format!("`{port}` is not a port"))?;
    let program = (look.program_of)(port_n);
    match program.as_deref().and_then(|c| program_version(c, &tools)) {
        Some(v) if v == SCCACHE_VERSION && program.as_deref().and_then(|c| program_path(c, &tools)).as_deref() == Some(bin) => {}
        Some(v) => {
            let gone = matches!(there(tools.join(&v).join("sccache").metadata()), There::No);
            let who = match stopped {
                Some(st) if st.before.is_some() && (look.listener_id)(port_n) == st.before => format!(
                    "the old server is still the listener: it did not end ({}); no other tool started it",
                    st.note
                ),
                Some(st) => format!("a tool of another checkout started it first (the stop: {})", st.note),
                None => "it came up without this restart's stop".to_string(),
            };
            let next = if gone {
                format!(
                    "its program file {}/{v}/sccache is gone: put that release back there first (or end the server process yourself)",
                    tools.display()
                )
            } else {
                format!(
                    "stop it with its own program once nothing compiles ({}/{v}/sccache --stop-server)",
                    tools.display()
                )
            };
            return Err(format!(
                "after the start the server on port {port} runs release {v}, not {SCCACHE_VERSION}: {who}. Next: {next}, then run `./dev sccache restart` again; merge main into the worktrees that still pin {v}"
            ));
        }
        None => {
            return Err(format!(
                "after the start the program that listens on port {port} cannot be told or is not this tool's ({}); the release is not proven. Next: look at it yourself (`sudo lsof -nP -iTCP:{port} -sTCP:LISTEN`) and run `./dev sccache restart` again",
                program.as_deref().unwrap_or("unknown")
            ));
        }
    }
    let mut fixed = Vec::new();
    if let Some(launch) = launch {
        let named = match there(std::fs::read_to_string(run.join("launcher"))) {
            There::Yes(named) => named,
            There::No => String::new(),
            There::NotKnown(e) => format!("not known: {e}"),
        };
        if Path::new(named.trim()) != launch {
            std::fs::write(run.join("launcher"), launch.display().to_string()).map_err(|e| {
                format!(
                    "the launcher file in {} names {named:?} and could not be put right: {e}",
                    run.display()
                )
            })?;
            fixed.push(format!("the launcher file named {named:?}, now {}", launch.display()));
        }
    }
    if let Some(root) = &setup.root {
        match ensure_machine_config(root, &rustc_wrapper_for(bin), setup.moves) {
            Ok(MachineConfig::Written) => fixed.push(format!(
                "the shared configuration {}/.cargo/config.toml named another shim, now {}",
                root.display(),
                rustc_wrapper_for(bin).display()
            )),
            Ok(MachineConfig::Current) => {}
            Ok(MachineConfig::Other(named)) => fixed.push(format!(
                "the shared configuration {}/.cargo/config.toml goes on with the wrapper {}, which other worktrees use too; only a restart in the main checkout moves it",
                root.display(),
                named.display()
            )),
            Ok(MachineConfig::Foreign) => fixed.push(format!(
                "the shared configuration {}/.cargo/config.toml is not this tool's, so it was left as it is and may name another shim",
                root.display()
            )),
            Err(e) => {
                return Err(format!(
                    "the shared configuration {}/.cargo/config.toml could not be checked or put right: {e}",
                    root.display()
                ));
            }
        }
    } else if setup.exe.is_some() {
        fixed.push("no worktree root is set (git config paddock.worktreeRoot), so the shared configuration was not checked".to_string());
    }
    Ok(fixed)
}

fn restart_with_setup(env: &HashMap<String, String>, max: Duration, look: &Look<'_>, setup: &Setup) -> Result<String, String> {
    if let Some(why) = declined(env) {
        return Err(format!("no server is managed here: {why}"));
    }
    let bin = ensure_binary(env, Install::OnDemand).map_err(|e| format!("sccache {SCCACHE_VERSION} is not available: {e}"))?;
    let run = run_folder(env)?;
    std::fs::create_dir_all(&run).map_err(|e| format!("cannot make the server's folder {}: {e}", run.display()))?;
    let port = server_port(env);
    // A fresh bypass says the server is stuck (used below to tell the person what to do). It is cleared as soon as nothing listens on the
    // port any more, just before the start (a server that still listens keeps it: a restart that did not happen ends nothing).
    let silent = probe::bypass_age(&run, &port).is_some();
    let mut launch = None;
    let mut stopped: Option<Stopped> = None;
    let up = match (look.listening)(env) {
        Listening::Yes => true,
        Listening::No => false,
        Listening::NotKnown(why) => {
            return Err(format!(
                "whether a server listens on port {port} is not known ({why}); nothing was stopped or started. Run `./dev sccache restart` again"
            ));
        }
    };
    if up {
        let port_n: u16 = port.parse().map_err(|_| format!("`{port}` is not a port"))?;
        let tools = tools_folder(env)?;
        our_server(look, port_n, &tools)?;
        if newer_setup(&run).map_err(|why| format!("{why}. Then run `./dev sccache restart` again; nothing was stopped"))? {
            return Err(format!(
                "the server on port {port} was started by a newer tool; an older one never replaces it. Run `./dev sccache restart` from the newer checkout"
            ));
        }
        // Before anything is stopped (and so before any wait): from here a compile that finds no server starts THIS release.
        launch = put_launch_right(&bin, &run, setup)?;
        let backend = Backend::Local {
            dir: cache_dir(env)?,
            size: cache_size(env),
        };
        let server = Server {
            bin: &bin,
            run: &run,
            backend: &backend,
            creds: None,
            log_level: "warn".into(),
            basedirs: Vec::new(),
        };
        // Asked and stopped with the program the listener runs (its own release), never with this tool's pin.
        let running = our_server(look, port_n, &tools)?;
        let server = server.via(&running);
        (look.say)(&format!(
            "local-sccache: restart waits for the server on port {port} ({}, program {}) until no compile runs through it, at most {} s",
            (look.listener_id)(port_n).map_or_else(|| "pid unknown".to_string(), |id| format!("{id:?}")),
            running.display(),
            max.as_secs()
        ));
        let started = std::time::Instant::now();
        loop {
            match idle_now(&server, env, look, port_n) {
                Idle::Quiet => break,
                Idle::Unreadable(why) => {
                    let next = if silent {
                        // This tool never ends a process it cannot ask: a person does.
                        format!(
                            "the server did not answer a test compile either, so it is stuck: end its process {} yourself (this tool never stops a server that answers nothing)",
                            (look.listener_id)(port_n).map_or_else(
                                || format!("(its pid could not be read; see `sudo lsof -nP -iTCP:{port} -sTCP:LISTEN`)"),
                                |id| format!("{id:?}")
                            )
                        )
                    } else if !matches!(there(running.metadata()), There::No) {
                        format!("stop it yourself (`{} --stop-server`)", running.display())
                    } else {
                        format!(
                            "its program file {} is gone: put that release back there first (or end the server process yourself), then stop it",
                            running.display()
                        )
                    };
                    return Err(format!(
                        "the statistics of the server on port {port} cannot be read with its own program {} ({}); it is left running, nothing was measured about builds. Next: {next}, and run `./dev sccache restart` again",
                        running.display(),
                        why.trim()
                    ));
                }
                Idle::Busy => {}
            }
            // clock: matter — the longest wait that a person gave; the server runs on, and that is said
            if started.elapsed() >= max {
                return Err(format!(
                    "the server on port {port} was still busy after {} s (a compile runs through it); it is left running. Run `./dev sccache restart` again when the builds are done",
                    max.as_secs()
                ));
            }
            std::thread::sleep(look.idle_window.max(Duration::from_millis(50)));
        }
        // The program is asked once more right before the stop: the port may have changed hands while this waited.
        our_server(look, port_n, &tools)?;
        let before = (look.listener_id)(port_n);
        let stop = server.call("--stop-server").run(env, &mut std::io::sink());
        let note = match &stop {
            Ok(r) if r.success => "its --stop-server answered".to_string(),
            Ok(r) => format!("its --stop-server failed ({}): {}", r.how, tail(&r.stderr, 2).trim()),
            Err(e) => format!("its --stop-server could not be run: {e}"),
        };
        let asked = std::time::Instant::now();
        loop {
            let now = (look.listening)(env);
            if now == Listening::No {
                break;
            }
            let id = (look.listener_id)(port_n);
            // Another process has the port, so the old one let go of it.
            if now == Listening::Yes && before.is_some() && id.is_some() && id != before {
                break;
            }
            // clock: matter — the longest wait that a person gave; nothing is started then, and that is said
            if asked.elapsed() >= max {
                let seen = match &now {
                    Listening::NotKnown(why) => format!("whether anybody still listens is not known: {why}"),
                    _ if before.is_some() && id == before => format!(
                        "the same process still listens: {}",
                        id.map_or_else(String::new, |i| format!("{i:?}"))
                    ),
                    _ => "which process listens is not known".to_string(),
                };
                return Err(format!(
                    "the server on port {port} did not end after its stop within {} ({note}). Whether it is still ending is not known ({seen}), and it is left as it is. Next: run `./dev sccache restart` again in a minute. Only when it says the same then, end that process yourself first",
                    crate::wait::fmt_duration(max),
                ));
            }
            std::thread::sleep(look.idle_window.max(Duration::from_millis(50)));
        }
        stopped = Some(Stopped { before, note });
    }
    if launch.is_none() {
        // No server ran: nothing to wait for, the same put-right before this call starts one.
        launch = put_launch_right(&bin, &run, setup)?;
    }
    // The bypass was about the server that is gone (stopped here, or it was gone already), and with it still fresh the start below would start
    // none. A server that still listens keeps its bypass: the restart has ended above.
    probe::clear_bypass(&run, &port);
    match prepare_look(env, Install::OnDemand, here().as_deref(), look) {
        Outcome::Ready(r) => {
            let fixed = after_start(env, &run, &bin, launch.as_deref(), setup, look, stopped.as_ref())?;
            let tail = if fixed.is_empty() {
                String::new()
            } else {
                format!("; also: {}", fixed.join("; "))
            };
            Ok(format!(
                "the sccache server on port {port} runs release {SCCACHE_VERSION} with the current settings ({} variable(s) for builds){tail}",
                r.vars.len()
            ))
        }
        Outcome::Off { reason, .. } => Err(reason),
    }
}

/// The binary a listener runs when it is one of this tool's home (`<tools>/<version>/sccache`), whatever release it is.
fn program_path(command: &str, tools_sccache: &Path) -> Option<PathBuf> {
    if !is_our_program(command, tools_sccache) {
        return None;
    }
    let version = program_version(command, tools_sccache)?;
    Some(tools_sccache.join(version).join("sccache"))
}

/// The release folder name of the `sccache` binary a listener runs (`<tools>/<version>/sccache`), when it is one of this tool's home.
fn program_version(command: &str, tools_sccache: &Path) -> Option<String> {
    if !is_our_program(command, tools_sccache) {
        return None;
    }
    let dir = tools_sccache.to_string_lossy();
    let rest = command.strip_prefix(dir.as_ref())?.strip_prefix('/')?;
    rest.split_once('/').map(|(version, _)| version.to_string())
}

/// Whether release `a` is older than `b` (dotted numbers; a part that is not a number counts as 0).
fn release_older(a: &str, b: &str) -> bool {
    let parts = |v: &str| v.split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    parts(a) < parts(b)
}

/// The one warning when the server in use runs another release than this tool pins. Older: an older worktree's tool started or put it
/// back. Newer: this worktree is behind main.
fn version_notice(env: &HashMap<String, String>, running: &str) -> String {
    let port = server_port(env);
    if release_older(running, SCCACHE_VERSION) {
        format!(
            "::warning::local-sccache: the sccache server on port {port} runs release {running}, but this tool pins {SCCACHE_VERSION} (an older worktree's tool started or restarted it). It is used as it is (reads and writes still work, and entries are shared across releases), but only {SCCACHE_VERSION} keeps its job slots when a client is killed. Next: run `./dev sccache restart` from a checkout of main (it waits until nothing compiles)."
        )
    } else {
        format!(
            "::warning::local-sccache: the sccache server on port {port} runs release {running}, newer than the {SCCACHE_VERSION} this tool pins (this worktree is behind main, or the pin was reverted on purpose). It is used as it is. Next: merge origin/main into this worktree, or run `./dev sccache restart` from this checkout if the older release is wanted."
        )
    }
}

/// The program of the server on `port`, when it is ours: only that one may be stopped.
///
/// # Errors
/// Another program listens there, or which one does is not known.
fn our_server(look: &Look<'_>, port: u16, tools: &Path) -> Result<PathBuf, String> {
    let command = (look.program_of)(port).ok_or_else(|| {
        format!(
            "which program listens on port {port} is not known, so it is not touched (the system does not name another user's). Next: look with `sudo lsof -nP -iTCP:{port} -sTCP:LISTEN`, end that program yourself if it should not be there, then run `./dev sccache restart` again"
        )
    })?;
    program_path(&command, tools).ok_or_else(|| {
        format!("the server on port {port} is not ours (it does not run a sccache binary of this tool's home); it is not touched")
    })
}

/// The one warning for a server that was already running (not started by this call) and is read-only: it is somebody else's, so it
/// is neither stopped nor restarted, and its reads still give hits.
fn already_running_read_only_warning(env: &HashMap<String, String>, log: &Path) -> String {
    format!(
        "::warning::local-sccache: the sccache server already running on port {} is read-only (its startup write check failed), so no compile is stored, only read. It is not this call's, so it is not stopped. Its log: {}. Next: stop it yourself (`sccache --stop-server`) or wait for its owner; this build keeps using it read-only.",
        server_port(env),
        log.display()
    )
}

/// [`prepare`], and the warning for a failure (once per call), as the tools that start builds use it.
pub fn prepare_and_say(env: &HashMap<String, String>, install: Install) -> Option<Ready> {
    say_off(prepare(env, install))
}

fn say_off(outcome: Outcome) -> Option<Ready> {
    match outcome {
        Outcome::Ready(r) => Some(r),
        Outcome::Off { reason, warn } => {
            if warn {
                eprintln!("::warning::local-sccache: building without the compile cache: {reason}");
            }
            None
        }
    }
}

/// The wrapper, prepared on first use and never before: a tool that only plans, lists or runs a non-cargo step must not start a
/// server (ER-45), and a test that spawns `paddock-dev` must not reach [`prepare`] unless it runs a cargo step through it.
pub struct Lazy {
    env: HashMap<String, String>,
    cell: std::sync::OnceLock<Option<Ready>>,
}

impl Lazy {
    /// No wrapper, ever (tests).
    pub fn off() -> Lazy {
        Lazy {
            env: HashMap::new(),
            cell: std::sync::OnceLock::from(None),
        }
    }

    /// A wrapper that is already there (tests of the call's environment).
    pub fn ready(r: Ready) -> Lazy {
        Lazy {
            env: HashMap::new(),
            cell: std::sync::OnceLock::from(Some(r)),
        }
    }

    /// Prepared with [`Install::Never`] from `env` when [`Lazy::get`] is first called.
    pub fn on_demand(env: HashMap<String, String>) -> Lazy {
        Lazy {
            env,
            cell: std::sync::OnceLock::new(),
        }
    }

    /// The wrapper, preparing it now when this is the first call.
    pub fn get(&self) -> Option<&Ready> {
        self.cell.get_or_init(|| prepare_and_say(&self.env, Install::Never)).as_ref()
    }
}

/// Warnings for a shell that is about to build: a `CARGO_TARGET_DIR` (or `CARGO_BUILD_TARGET_DIR`) in its environment defeats the
/// cache (sccache hashes it, and the variable outranks the configuration the tools pass).
pub fn shell_warnings(env: &HashMap<String, String>) -> Vec<String> {
    ["CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR"]
        .iter()
        .filter(|k| env.get(**k).is_some_and(|v| !v.is_empty()))
        .map(|k| {
            format!(
                "::warning::local-sccache: your shell exports {k}; sccache hashes it, so builds miss the cache across worktrees. Next: `unset {k}` and pass the folder as `--config build.target-dir=...`"
            )
        })
        .collect()
}

/// Adds the wrapper's variables to a call.
pub fn apply(call: ToolCall, ready: &Ready) -> ToolCall {
    ready.vars.iter().fold(call, |c, (k, v)| c.env(k, v))
}

/// A build that runs without the cache because the server did not answer or cannot be used: `PADDOCK_SCCACHE=off`, which the shim
/// honours (the worktree's cargo configuration names the shim even when this tool sets no `RUSTC_WRAPPER`). A choice ([`declined`]: CI,
/// `PADDOCK_SCCACHE=off`, another wrapper that the caller set) is left as it is.
pub fn apply_off(call: ToolCall, env: &HashMap<String, String>) -> ToolCall {
    if declined(env).is_some() {
        return call;
    }
    call.env(PADDOCK_SCCACHE.name, "off")
}

/// The wrapper's variables when there is one, else the build runs without the cache ([`apply_off`]): the one place that decides, for every
/// runner of a cargo call (the push gates and the generators).
pub fn apply_or_off(call: ToolCall, wrapper: Option<&Ready>, env: &HashMap<String, String>) -> ToolCall {
    match wrapper {
        Some(w) => apply(call, w),
        None => apply_off(call, env),
    }
}

/// `export` lines for a shell (`eval "$(./dev sccache env)"`): single-quoted, so a path never splits or expands.
pub fn shell_lines(ready: &Ready) -> Vec<String> {
    ready
        .vars
        .iter()
        .map(|(k, v)| format!("export {k}='{}'", v.replace('\'', r"'\''")))
        .collect()
}

/// The error code and message of an S3 error body (`<Code>AccessDenied</Code><Message>..</Message>`), for a log line: both are the
/// server's words about the request, never the key.
pub fn s3_error(body: &str) -> String {
    let tag = |t: &str| {
        body.split(&format!("<{t}>"))
            .nth(1)
            .and_then(|r| r.split(&format!("</{t}>")).next())
            .map(str::to_string)
    };
    match (tag("Code"), tag("Message")) {
        (Some(c), Some(m)) => format!(" ({c}: {})", m.chars().take(200).collect::<String>()),
        (Some(c), None) => format!(" ({c})"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    /// Who listens, for a fixture whose socket can't end because the test holds it: this process until the fake was stopped (it then writes
    /// `stopped`), then once another process, so the restart sees that the old one let go of the port. Later nobody can tell.
    #[cfg(unix)]
    fn taken_over_after(stopped: PathBuf) -> impl Fn(u16) -> Option<paddock_proc::ProcessId> {
        let told = std::cell::Cell::new(false);
        let me = paddock_proc::ProcessId::of(std::process::id()).unwrap();
        move |_| match (stopped.try_exists().unwrap(), told.get()) {
            (false, _) => Some(me),
            (true, false) => {
                told.set(true);
                Some(paddock_proc::ProcessId::new(paddock_testkit::process::NOBODY, me.started()))
            }
            (true, true) => None,
        }
    }

    /// A [`Look`] of fakes for a test: no idle wait, the real listener lookup and the probe times of a test.
    #[cfg(unix)]
    fn test_look<'a>(
        program_of: &'a dyn Fn(u16) -> Option<String>,
        has_children: &'a dyn Fn(u16) -> bool,
        say: &'a dyn Fn(&str),
    ) -> Look<'a> {
        Look {
            program_of,
            listening: &listening,
            has_children,
            say,
            idle_window: Duration::ZERO,
            listener_id: &probe::listener_id,
            limits: probe::Limits::real(),
        }
    }

    #[test]
    fn an_s3_error_body_gives_its_code_and_message_and_never_more() {
        let body = "<?xml version=\"1.0\"?><Error><Code>AccessDenied</Code><Message>no</Message><Key>secret</Key></Error>";
        assert_eq!(s3_error(body), " (AccessDenied: no)");
        assert_eq!(s3_error("<Code>Slow</Code>"), " (Slow)");
        assert_eq!(s3_error("not xml"), "");
        let long = format!("<Code>C</Code><Message>{}</Message>", "m".repeat(300));
        assert_eq!(s3_error(&long).len(), " (C: )".len() + 200);
    }

    use super::*;

    /// [`super::prepare`] from a folder that is no repository: no worktree of the machine is read (ER-14, ER-46).
    fn prepare(env: &HashMap<String, String>, install: Install) -> Outcome {
        static HERE: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
        let here = HERE.get_or_init(|| tempfile::tempdir().unwrap());
        prepare_in(env, install, Some(here.path()), &|_| {})
    }

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn ci_an_explicit_off_and_a_callers_own_wrapper_leave_the_build_alone_without_a_warning() {
        for e in [
            env(&[("CI", "true")]),
            env(&[("GITHUB_ACTIONS", "true")]),
            env(&[("PADDOCK_SCCACHE", "off")]),
            env(&[("RUSTC_WRAPPER", "/x/sccache")]),
        ] {
            assert!(declined(&e).is_some(), "{e:?}");
            assert!(matches!(prepare(&e, Install::OnDemand), Outcome::Off { warn: false, .. }));
        }
        assert!(declined(&env(&[])).is_none());
    }

    #[test]
    fn the_cache_folder_and_size_are_the_machines_profile_when_set() {
        let e = env(&[("SCCACHE_DIR", "/v/sccache"), ("SCCACHE_CACHE_SIZE", "60G")]);
        assert_eq!(cache_dir(&e).unwrap(), "/v/sccache");
        assert_eq!(cache_size(&e), "60G");
        let e = env(&[("PADDOCK_DEV_HOME", "/h")]);
        // Joined by the OS's separator (`/h\\sccache` on Windows, run 8209): compare as paths, not as text.
        assert_eq!(Path::new(&cache_dir(&e).unwrap()), Path::new("/h").join("sccache"));
        assert_eq!(cache_size(&e), DEFAULT_SIZE);
        assert_eq!(
            install_path(&e).unwrap(),
            Path::new("/h/tools/sccache").join(SCCACHE_VERSION).join(tool_cache::exe("sccache"))
        );
    }

    #[test]
    fn a_server_with_another_backend_or_folder_is_not_ours() {
        let local = "Cache location                  Local disk: \"/v/sccache\"\nCache size  0 bytes\n";
        let me = Backend::Local {
            dir: "/v/sccache".into(),
            size: "1G".into(),
        };
        assert!(me.matches_stats(local));
        assert!(
            !Backend::Local {
                dir: "/other".into(),
                size: "1G".into()
            }
            .matches_stats(local)
        );
        assert!(!me.matches_stats("Cache location                  Redis: redis://x\n"));
        let s3 = backend(&env(&[
            ("PADDOCK_SCCACHE_BACKEND", "s3"),
            ("PADDOCK_SCCACHE_S3_BUCKET", "b1"),
            ("PADDOCK_SCCACHE_S3_ENDPOINT", "h:1"),
        ]))
        .unwrap();
        assert!(s3.matches_stats(&format!(
            "Cache location                  s3, name: b1, prefix: /{}/\n",
            default_prefix()
        )));
        assert!(
            !s3.matches_stats("Cache location                  s3, name: b1, prefix: /paddock/\n"),
            "the older default is another prefix"
        );
        assert!(!s3.matches_stats(local));
    }

    #[test]
    fn the_stats_must_name_exactly_this_folder_bucket_and_prefix() {
        let line = |loc: &str| format!("Compile requests  0\nCache location                  {loc}\n");
        let local = |d: &str| Backend::Local {
            dir: d.into(),
            size: "1G".into(),
        };
        assert!(local("/a/b").matches_stats(&line("Local disk: \"/a/b\"")));
        for other in [
            "Local disk: \"/a/b2\"",
            "Local disk: \"/x/a/b\"",
            "Local disk: \"/a\"",
            "Local disk: /a/b",
        ] {
            assert!(!local("/a/b").matches_stats(&line(other)), "{other}");
        }
        let s3 = |prefix: &str| {
            backend(&env(&[
                ("PADDOCK_SCCACHE_BACKEND", "s3"),
                ("PADDOCK_SCCACHE_S3_BUCKET", "b1"),
                ("PADDOCK_SCCACHE_S3_ENDPOINT", "h:1"),
                ("PADDOCK_SCCACHE_S3_PREFIX", prefix),
            ]))
            .unwrap()
        };
        assert!(s3("paddock").matches_stats(&line("s3, name: b1, prefix: /paddock/")));
        assert!(!s3("paddock").matches_stats(&line("s3, name: b1, prefix: /paddock2/")));
        assert!(!s3("paddock").matches_stats(&line("s3, name: b10, prefix: /paddock/")));
        assert!(!s3("paddock").matches_stats(&line("s3, name: b1, prefix: /")));
    }

    fn child_of(arg: &str, backend: &Backend, parent: &HashMap<String, String>) -> Vec<(String, String)> {
        let server = Server {
            bin: Path::new("/h/tools/sccache/0.20.1/sccache"),
            run: Path::new("/h/sccache-run"),
            backend,
            creds: None,
            log_level: "warn".into(),
            basedirs: Vec::new(),
        };
        server
            .call(arg)
            .pass(["TMPDIR", "TMP", "TEMP", "SCCACHE_ERROR_LOG", "SCCACHE_IDLE_TIMEOUT"])
            .child_env(parent)
    }

    fn last(child: &[(String, String)], k: &str) -> Option<String> {
        child.iter().rev().find(|(n, _)| n == k).map(|(_, v)| v.clone())
    }

    /// The server outlives the process that starts it, so it must not inherit that process's temporary folder: builds fail once
    /// a job's folder is deleted (measured in review of 872ab6743).
    #[test]
    fn the_server_runs_in_a_tool_owned_folder_whatever_the_starters_tmpdir_is() {
        let backend = Backend::Local {
            dir: "/c".into(),
            size: "1G".into(),
        };
        let parent = env(&[
            ("TMPDIR", "/jobs/gone"),
            ("TMP", "/jobs/gone"),
            ("TEMP", "/jobs/gone"),
            ("PATH", "/usr/bin"),
        ]);
        for arg in ["--start-server", "--show-adv-stats"] {
            let child = child_of(arg, &backend, &parent);
            for k in ["TMPDIR", "TMP", "TEMP"] {
                assert_eq!(last(&child, k).as_deref(), Some("/h/sccache-run"), "{arg} {k}: {child:?}");
                assert_eq!(child.iter().filter(|(n, _)| n == k).count(), 1, "one value, no inherited copy: {k}");
            }
        }
        let home = env(&[("PADDOCK_DEV_HOME", "/h")]);
        assert_eq!(run_folder(&home).unwrap(), Path::new("/h/sccache-run"));
        assert!(
            run_folder(&home).unwrap().as_os_str().len() < SHORT_RUN_PATH,
            "short, for macOS's 104-byte socket paths"
        );
    }

    /// ER-27: the server always logs its errors to a file in its own folder, whatever the caller's environment says, and never
    /// exits on its own (a build that found none would start one with the build's environment, S3 without keys).
    #[test]
    fn the_server_logs_to_its_folder_never_idles_out_and_asks_no_metadata_service() {
        let local = Backend::Local {
            dir: "/c".into(),
            size: "1G".into(),
        };
        let parent = env(&[
            ("SCCACHE_ERROR_LOG", "/elsewhere/x.log"),
            ("SCCACHE_IDLE_TIMEOUT", "600"),
            ("PATH", "/usr/bin"),
        ]);
        let child = child_of("--start-server", &local, &parent);
        assert_eq!(
            last(&child, "SCCACHE_ERROR_LOG").map(std::path::PathBuf::from),
            Some(Path::new("/h/sccache-run").join("sccache.log")),
            "{child:?}"
        );
        assert_eq!(last(&child, "SCCACHE_IDLE_TIMEOUT").as_deref(), Some("0"), "{child:?}");
        assert_eq!(last(&child, "SCCACHE_LOG").as_deref(), Some("warn"));
        assert!(last(&child, "AWS_EC2_METADATA_DISABLED").is_none(), "only for S3");
        let s3 = backend(&env(&[
            ("PADDOCK_SCCACHE_BACKEND", "s3"),
            ("PADDOCK_SCCACHE_S3_BUCKET", "b"),
            ("PADDOCK_SCCACHE_S3_ENDPOINT", "h:1"),
        ]))
        .unwrap();
        assert_eq!(
            last(&child_of("--start-server", &s3, &parent), "AWS_EC2_METADATA_DISABLED").as_deref(),
            Some("true")
        );
        // A build that has to start a server itself gets the same two protections.
        for b in [&local, &s3] {
            let vars = ready_vars(Path::new("/b/sccache"), b, &[]);
            assert!(vars.contains(&("SCCACHE_IDLE_TIMEOUT".into(), "0".into())), "{vars:?}");
            assert!(
                vars.iter()
                    .all(|(k, _)| !k.starts_with("AWS_ACCESS") && !k.starts_with("AWS_SECRET")),
                "never a key"
            );
        }
        assert!(ready_vars(Path::new("/b/sccache"), &s3, &[]).contains(&("AWS_EC2_METADATA_DISABLED".into(), "true".into())));
    }

    #[test]
    fn the_cache_mode_is_read_from_the_advanced_stats() {
        assert_eq!(
            cache_mode("Cache location  x\nEffective cache mode            ReadOnly\n"),
            Some("ReadOnly")
        );
        assert_eq!(cache_mode("Effective cache mode            ReadWrite"), Some("ReadWrite"));
        assert_eq!(cache_mode("Cache location  x\n"), None);
    }

    /// A stand-in sccache: `--version`, start and stop are recorded, and the stats say read-only for the first `readonly_starts`
    /// starts (sccache 0.19.0 keeps a failed startup write check for the server's whole life). Each start makes a file
    /// `starts-<n>` beside it (up to four), so the number of starts is which of them exist.
    #[cfg(unix)]
    fn fake(
        readonly_starts: u32,
        foreign_location: Option<&str>,
    ) -> (tempfile::TempDir, HashMap<String, String>, paddock_testkit::Installed) {
        use paddock_testkit::{Actions, Case, StandIn};
        let home = tempfile::tempdir().unwrap();
        let e = env(&[
            ("PADDOCK_DEV_HOME", home.path().to_str().unwrap()),
            ("SCCACHE_DIR", home.path().join("cache").to_str().unwrap()),
            ("PATH", "/usr/bin:/bin"),
            // A port nothing listens on: the default 4226 is the machine's own server, which a test must never see (ER-14).
            ("SCCACHE_SERVER_PORT", free_port().to_string().as_str()),
        ]);
        let bin = install_path(&e).unwrap();
        let dir = bin.parent().unwrap();
        std::fs::create_dir_all(dir).unwrap();
        let starts = |n: u32| dir.join(format!("starts-{n}"));
        let location = match foreign_location {
            Some(l) if l.starts_with(MULTILEVEL_LOCATION) => format!("{CHAIN_COUNTERS}Cache location                  {l}"),
            Some(l) => format!("Cache location                  {l}"),
            None => "Cache location                  Local disk: \"{env:SCCACHE_DIR}\"".to_string(),
        };
        let stats = |mode: &str| {
            Actions::new()
                .stdout_with(&location)
                .stdout(&format!("Effective cache mode            {mode}"))
        };
        let mut fake = StandIn::new(dir, "sccache")
            .records_args()
            .stdout("sccache 0.22.0")
            .when_args(&["--stop-server"], Actions::new())
            .when(
                &Case::new()
                    .args_start_with(&["--show-adv-stats"])
                    .file_missing(&starts(readonly_starts + 1)),
                stats("ReadOnly"),
            )
            .when(
                &Case::new()
                    .args_start_with(&["--show-adv-stats"])
                    .file_exists(&starts(readonly_starts + 1)),
                stats("ReadWrite"),
            );
        for n in 1..=4 {
            let mut case = Case::new().args_start_with(&["--start-server"]).file_missing(&starts(n));
            if n > 1 {
                case = case.file_exists(&starts(n - 1));
            }
            fake = fake.when(&case, Actions::new().writes(&starts(n), ""));
        }
        // Last, so it is asked first: a server that is already up answers every start with this.
        fake = fake.when(
            &Case::new()
                .args_start_with(&["--start-server"])
                .file_exists(&dir.join("address-in-use")),
            Actions::new().stderr("Address in use (os error 48)").exit(1),
        );
        let installed = fake.install().unwrap();
        write_shim(installed.program()).unwrap(); // what `./dev sccache env` did once on this machine
        (home, e, installed)
    }

    use paddock_testkit::net::refused_port as free_port;

    #[test]
    fn the_tool_waits_5_seconds_for_a_connection_and_a_test_as_long_as_the_hang_guard() {
        assert_eq!((CONNECT_LIMIT.as_secs(), connect_limit()), (5, paddock_testkit::HANG_GUARD));
    }

    #[test]
    fn listening_sees_a_listener_and_not_a_free_port() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port().to_string();
        assert_eq!(listening(&env(&[("SCCACHE_SERVER_PORT", port.as_str())])), Listening::Yes);
        drop(l);
        // On Windows too, where the system needs 2.1 s for its "no".
        assert_eq!(
            listening(&env(&[("SCCACHE_SERVER_PORT", free_port().to_string().as_str())])),
            Listening::No
        );
        assert!(
            matches!(listening(&env(&[("SCCACHE_SERVER_PORT", "not-a-port")])), Listening::NotKnown(why) if why.contains("not-a-port"))
        );
    }

    #[test]
    fn only_a_refusal_says_that_nobody_listens() {
        use std::io::{Error, ErrorKind};
        assert_eq!(heard(Ok(())), Listening::Yes);
        assert_eq!(heard::<()>(Err(ErrorKind::ConnectionRefused.into())), Listening::No);
        for kind in [
            ErrorKind::TimedOut,
            ErrorKind::PermissionDenied,
            ErrorKind::AddrNotAvailable,
            ErrorKind::Other,
        ] {
            let why = Error::from(kind).to_string();
            assert_eq!(heard::<()>(Err(kind.into())), Listening::NotKnown(why));
        }
    }

    /// A server already listening on the port is not started again (its error log would get "Address in use" on every call),
    /// and it is not ours, so a read-only one is not stopped either.
    #[cfg(unix)]
    #[test]
    fn a_listening_server_is_not_started_again() {
        let (_h, mut e, bin) = fake(0, None);
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        e.insert("SCCACHE_SERVER_PORT".into(), l.local_addr().unwrap().port().to_string());
        assert!(matches!(prepare(&e, Install::Never), Outcome::Ready(_)));
        assert_eq!(calls(&bin), Vec::<String>::new(), "no --start-server, no --stop-server");
    }

    /// A typed step finds our server up: one that listens is asked whether it answers, and none is started beside it. Nothing at all is asked
    /// where the cache is declined or where none is installed.
    #[cfg(unix)]
    #[test]
    fn a_typed_step_asks_the_server_that_listens_and_starts_one_only_where_none_does() {
        let (_h, e, bin) = fake(0, None);
        let with = |k: &str, v: &str| {
            let mut e = e.clone();
            e.insert(k.into(), v.into());
            e
        };
        start_before_step(&with("PADDOCK_SCCACHE", "off"));
        start_before_step(&with("CI", "true"));
        start_before_step(&with("PADDOCK_DEV_HOME", "/nowhere"));
        assert_eq!(bin.calls().unwrap(), Vec::<Vec<String>>::new(), "nothing is asked of it");
        let up = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        start_before_step(&with("SCCACHE_SERVER_PORT", &up.local_addr().unwrap().port().to_string()));
        assert!(
            bin.calls().unwrap().iter().any(|c| c[0] == "--show-adv-stats"),
            "the server that listens is asked"
        );
        assert_eq!(calls(&bin), Vec::<String>::new(), "none is started beside it");
        start_before_step(&e);
        assert_eq!(calls(&bin), ["--start-server"]);
    }

    /// The marks by which a step, a test or a runner ends what it started stay behind, or the server would end with the one that started it.
    #[test]
    fn the_server_gets_no_mark_of_who_started_it() {
        let marks = [
            ("PADDOCK_SCOPE_1_2_3", "1"),
            ("PADDOCK_REAPER_ID", "mark"),
            (paddock_env::lifeline::VAR, "1"),
            ("RUNNER_TRACKING_ID", "mark"),
        ];
        let parent = env(&[&marks[..], &[("PATH", "/usr/bin")]].concat());
        let local = Backend::Local {
            dir: "/c".into(),
            size: "1G".into(),
        };
        let child = child_of("--start-server", &local, &parent);
        assert!(last(&child, "PATH").is_some(), "positive control: what is on the list is handed on");
        for (mark, _) in marks {
            assert_eq!(last(&child, mark), None, "{child:?}");
        }
    }

    #[cfg(unix)]
    fn calls(bin: &paddock_testkit::Installed) -> Vec<String> {
        bin.calls()
            .unwrap()
            .into_iter()
            .filter_map(|a| a.into_iter().next())
            .filter(|a| a.starts_with("--start") || a.starts_with("--stop"))
            .collect()
    }

    /// What `prepare` says to the person, collected: the outcome and the notices.
    #[cfg(unix)]
    fn prepare_say(env: &HashMap<String, String>, install: Install) -> (Outcome, Vec<String>) {
        let said = std::cell::RefCell::new(Vec::new());
        let say = |l: &str| said.borrow_mut().push(l.to_string());
        let real = listener_command;
        let kids = listener_has_children;
        let out = prepare_look(env, install, None, &test_look(&real, &kids, &say));
        (out, said.into_inner())
    }

    /// User decision 723: a server this call started that came up read-only is not stopped here either; the wrapper is off, the cause and the
    /// log are named, and the next step is the explicit restart.
    #[cfg(unix)]
    #[test]
    fn a_server_that_comes_up_read_only_turns_the_wrapper_off_names_the_cause_and_the_restart_and_is_never_stopped() {
        let (h, e, bin) = fake(1, None);
        match prepare(&e, Install::Never) {
            Outcome::Off { reason, warn } => {
                assert!(warn);
                assert!(
                    reason.contains("came up read-only") && reason.contains("keeps that result"),
                    "{reason}"
                );
                let log = h.path().join("sccache-run/sccache.log");
                assert!(reason.contains(&log.display().to_string()), "the log path is named: {reason}");
                assert!(reason.contains("./dev sccache restart"), "{reason}");
            }
            Outcome::Ready(_) => panic!("a read-only server stores nothing"),
        }
        assert_eq!(calls(&bin), ["--start-server"], "one start, no stop");
    }

    /// ER-45: a gate (`Install::Never`) never writes the shim; with none it is off, with the next step.
    #[cfg(unix)]
    #[test]
    fn a_gate_without_the_shim_turns_the_wrapper_off_and_writes_nothing() {
        let (_h, e, bin) = fake(0, None);
        std::fs::remove_file(rustc_wrapper_for(bin.program())).unwrap();
        match prepare(&e, Install::Never) {
            Outcome::Off { reason, warn } => assert!(warn && reason.contains("Next: run `./dev sccache env`"), "{reason}"),
            Outcome::Ready(_) => panic!("no shim"),
        }
        assert!(
            matches!(prepare_in(&e, Install::ServerOnly, None, &|_| {}), Outcome::Ready(_)),
            "a typed step does without: its cargo has the machine's wrapper"
        );
        assert!(!rustc_wrapper_for(bin.program()).try_exists().unwrap());
        assert!(
            matches!(prepare(&e, Install::OnDemand), Outcome::Ready(_)),
            "the install path writes it"
        );
        assert!(rustc_wrapper_for(bin.program()).try_exists().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn a_read_write_server_is_left_running() {
        let (_h, e, bin) = fake(0, None);
        assert!(matches!(prepare(&e, Install::Never), Outcome::Ready(_)));
        assert_eq!(calls(&bin), ["--start-server"]);
    }

    /// A server that was already running (this call's `--start-server` failed with "Address in use") belongs to another agent or
    /// the user: it is never stopped, and a read-only one is used as it is (reads still hit) with one warning.
    #[cfg(unix)]
    #[test]
    fn an_already_running_read_only_server_is_never_stopped_and_is_warned_about() {
        let (h, e, bin) = fake(5, None);
        std::fs::write(bin.dir().join("address-in-use"), "").unwrap();
        std::fs::write(bin.dir().join("starts-1"), "").unwrap(); // the other owner's start: stats say read-only
        assert!(
            matches!(prepare(&e, Install::Never), Outcome::Ready(_)),
            "read-only is still used for reads"
        );
        assert_eq!(calls(&bin), ["--start-server"], "no --stop-server: the server is not ours");
        let warning = already_running_read_only_warning(&e, &h.path().join("sccache-run/sccache.log"));
        assert!(warning.starts_with("::warning::"), "{warning}");
        assert!(
            warning.contains("read-only") && warning.contains("sccache.log") && warning.contains("stop it yourself"),
            "{warning}"
        );
    }

    /// A server of somebody else's (another cache) is neither used nor stopped, read-only or not.
    #[cfg(unix)]
    #[test]
    fn a_foreign_read_only_server_is_never_stopped() {
        let (_h, e, bin) = fake(5, Some("Local disk: \"/somebody/else\""));
        match prepare(&e, Install::Never) {
            Outcome::Off { reason, warn } => assert!(warn && reason.contains("does not use this cache"), "{reason}"),
            Outcome::Ready(_) => panic!("not our cache"),
        }
        assert_eq!(calls(&bin), ["--start-server"]);
    }

    /// S3 without keys fails at once, before any binary is run or any request made (it used to hang about 75 s in the metadata
    /// lookup of a server that a build started).
    #[test]
    fn s3_without_keys_fails_fast_without_touching_the_binary_or_the_network() {
        let home = tempfile::tempdir().unwrap();
        let e = env(&[
            ("PADDOCK_DEV_HOME", home.path().to_str().unwrap()),
            ("PADDOCK_SCCACHE_BACKEND", "s3"),
            ("PADDOCK_SCCACHE_S3_BUCKET", "b"),
            ("PADDOCK_SCCACHE_S3_ENDPOINT", "10.255.255.1:15000"),
            ("PADDOCK_SCCACHE_ENV_FILE", home.path().join("none.env").to_str().unwrap()),
        ]);
        assert!(matches!(prepare(&e, Install::OnDemand), Outcome::Off { warn: true, .. }));
        assert!(
            !home.path().join("tools").try_exists().unwrap() && !home.path().join("sccache-run").try_exists().unwrap(),
            "nothing was made or run"
        );
    }

    #[test]
    fn a_shell_that_exports_the_target_folder_is_warned() {
        assert!(shell_warnings(&env(&[("PATH", "/x")])).is_empty());
        let w = shell_warnings(&env(&[("CARGO_TARGET_DIR", "/t"), ("CARGO_BUILD_TARGET_DIR", "/u")]));
        assert_eq!(w.len(), 2);
        assert!(w[0].starts_with("::warning::") && w[0].contains("unset CARGO_TARGET_DIR") && w[0].contains("--config build.target-dir"));
        assert_eq!(server_port(&env(&[])), "4226");
        assert_eq!(server_port(&env(&[("SCCACHE_SERVER_PORT", "4300")])), "4300");
    }

    #[test]
    fn a_server_that_is_already_running_is_not_a_failed_start() {
        let ran = |success: bool, stderr: &str| crate::ci_tool::Ran {
            success,
            code: None,
            how: String::new(),
            gave_up: false,
            stdout: Ok(String::new()),
            stderr: stderr.into(),
        };
        assert!(already_running(&ran(
            false,
            "sccache: error: Server startup failed: Address in use"
        )));
        assert!(!already_running(&ran(true, "Address in use")));
        assert!(!already_running(&ran(false, "permission denied")));
    }

    #[test]
    fn the_backend_is_one_setting_local_by_default() {
        assert!(matches!(
            backend(&env(&[("PADDOCK_DEV_HOME", "/h")])).unwrap(),
            Backend::Local { .. }
        ));
        assert!(
            backend(&env(&[("PADDOCK_SCCACHE_BACKEND", "s3")]))
                .unwrap_err()
                .contains("PADDOCK_SCCACHE_S3_BUCKET")
        );
        assert!(
            backend(&env(&[("PADDOCK_SCCACHE_BACKEND", "redis")]))
                .unwrap_err()
                .contains("local or s3")
        );
        let e = env(&[
            ("PADDOCK_SCCACHE_BACKEND", "s3"),
            ("PADDOCK_SCCACHE_S3_BUCKET", "sccache-paddock"),
            ("PADDOCK_SCCACHE_S3_ENDPOINT", "192.0.2.10:15000"),
        ]);
        let vars = backend(&e).unwrap().vars();
        assert!(vars.contains(&("SCCACHE_BUCKET".into(), "sccache-paddock".into())));
        assert!(vars.contains(&("SCCACHE_S3_USE_SSL".into(), "false".into())));
        assert!(
            vars.iter().all(|(k, _)| !k.starts_with("AWS_")),
            "a credential is never one of the settings"
        );
    }

    #[test]
    fn credentials_are_read_from_the_env_file_and_only_ever_reported_as_configured_or_missing() {
        let text = "# keys\nexport AWS_ACCESS_KEY_ID=\"AKIAEXAMPLE\"\nAWS_SECRET_ACCESS_KEY='s3cr3t'\nSCCACHE_REDIS=redis://x\n";
        let got = parse_env_file(text);
        assert_eq!(got.len(), 2, "no other line reaches the server: {got:?}");
        let c = Creds {
            pairs: got,
            env_ignored: false,
        };
        assert_eq!(c.status(), "configured");
        let shown = format!("{c:?}");
        assert!(!shown.contains("AKIAEXAMPLE") && !shown.contains("s3cr3t"), "{shown}");
        assert_eq!(
            Creds {
                pairs: Vec::new(),
                env_ignored: false
            }
            .status(),
            "missing"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_credentials_file_others_can_read_is_refused_and_a_missing_one_is_missing() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("s3.env");
        let e = env(&[("PADDOCK_SCCACHE_ENV_FILE", f.to_str().unwrap())]);
        assert_eq!(read_creds(&e).unwrap().status(), "missing");
        std::fs::write(&f, "AWS_ACCESS_KEY_ID=a\nAWS_SECRET_ACCESS_KEY=b\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        let why = read_creds(&e).unwrap_err();
        assert!(why.contains("chmod 600") && !why.contains("=a"), "{why}");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(read_creds(&e).unwrap().status(), "configured");
    }

    #[test]
    fn s3_without_credentials_turns_the_wrapper_off_with_a_warning_and_never_touches_the_network() {
        let home = tempfile::tempdir().unwrap();
        let e = env(&[
            ("PADDOCK_DEV_HOME", home.path().to_str().unwrap()),
            ("PADDOCK_SCCACHE_BACKEND", "s3"),
            ("PADDOCK_SCCACHE_S3_BUCKET", "b"),
            ("PADDOCK_SCCACHE_S3_ENDPOINT", "127.0.0.1:1"),
            ("PADDOCK_SCCACHE_ENV_FILE", home.path().join("none.env").to_str().unwrap()),
        ]);
        match prepare(&e, Install::OnDemand) {
            Outcome::Off { reason, warn } => assert!(warn && reason.contains("credentials are missing"), "{reason}"),
            Outcome::Ready(_) => panic!("no credentials"),
        }
    }

    #[test]
    fn shell_lines_quote_the_values() {
        let r = Ready {
            bin: "/b".into(),
            vars: vec![("RUSTC_WRAPPER".into(), "/a b/it's".into())],
        };
        assert_eq!(shell_lines(&r), [r"export RUSTC_WRAPPER='/a b/it'\''s'"]);
    }

    /// A missing sccache is not a failed build: the wrapper is off with a warning that names the cause and the next step.
    #[cfg(unix)]
    #[test]
    fn a_missing_sccache_turns_the_wrapper_off_with_a_warning() {
        let home = tempfile::tempdir().unwrap();
        let e = env(&[
            ("PADDOCK_DEV_HOME", home.path().to_str().unwrap()),
            ("SCCACHE_DIR", home.path().join("cache").to_str().unwrap()),
            // No network and no release at this base: the download fails.
            ("PADDOCK_SCCACHE_RELEASES", "file:///nonexistent-paddock-test"),
            ("PATH", "/usr/bin:/bin"),
        ]);
        match prepare(&e, Install::OnDemand) {
            Outcome::Off { reason, warn } => {
                assert!(warn, "a failure is said aloud");
                assert!(reason.contains("not available") && reason.contains("Next:"), "{reason}");
            }
            Outcome::Ready(_) => panic!("no sccache was installed, so it cannot be on"),
        }
    }

    /// A program that is there and is not the pinned release is not "not installed": the reason says what it answers.
    #[cfg(unix)]
    #[test]
    fn a_sccache_that_is_there_and_does_not_answer_is_named_with_what_it_said() {
        use paddock_testkit::StandIn;
        for (words, code, want) in [
            ("sccache 0.1.0", 0, "says it is 0.1.0"),
            ("", 3, "does not say which release it is"),
        ] {
            let home = tempfile::tempdir().unwrap();
            let e = super::private_run::private_env(home.path(), free_port()).unwrap();
            let bin = install_path(&e).unwrap();
            std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
            let _held = StandIn::new(bin.parent().unwrap(), "sccache")
                .stdout(words)
                .exit(code)
                .install()
                .unwrap();
            let Outcome::Off { reason, warn } = prepare(&e, Install::Never) else {
                panic!("it is not the pinned release")
            };
            assert!(warn && reason.contains(want) && !reason.contains("not installed"), "{reason}");
            assert!(reason.contains("./dev sccache env"), "{reason}");
        }
    }

    /// A build-starting tool never fetches anything: no network and no download in a gate's path.
    #[test]
    fn a_tool_that_starts_builds_never_installs() {
        let home = tempfile::tempdir().unwrap();
        let e = env(&[("PADDOCK_DEV_HOME", home.path().to_str().unwrap())]);
        match prepare(&e, Install::Never) {
            Outcome::Off { reason, warn } => assert!(warn && reason.contains("./dev sccache env"), "{reason}"),
            Outcome::Ready(_) => panic!("nothing is installed"),
        }
        assert!(!home.path().join("tools").try_exists().unwrap(), "nothing was made");
    }

    #[cfg(unix)]
    #[test]
    fn a_download_that_does_not_match_its_pin_is_never_installed() {
        let home = tempfile::tempdir().unwrap();
        let base = home.path().join("rel");
        let name = format!("sccache-v{SCCACHE_VERSION}-t");
        let dir = base.join(format!("v{SCCACHE_VERSION}"));
        std::fs::create_dir_all(&dir).unwrap();
        let stage = home.path().join("stage").join(&name);
        std::fs::create_dir_all(&stage).unwrap();
        let packed = paddock_testkit::StandIn::new(&stage, "sccache")
            .stdout("sccache 0.22.0")
            .files()
            .unwrap();
        paddock_testkit::exe::write_program(stage.join(&packed.program_name), packed.bundled()).unwrap();
        let archive = dir.join(format!("{name}.tar.gz"));
        let tar = ToolCall::new("tar")
            .args([
                "-czf",
                &archive.to_string_lossy(),
                "-C",
                &home.path().join("stage").to_string_lossy(),
                &name,
            ])
            .run(&env(&[("PATH", "/usr/bin:/bin")]), &mut std::io::sink())
            .unwrap();
        assert!(tar.success, "{}", tar.stderr);
        let sum = sha256_file(&dir.join(format!("{name}.tar.gz"))).unwrap();
        let e = env(&[("PATH", "/usr/bin:/bin")]);
        let bin = home.path().join("tools").join("sccache");
        std::fs::create_dir_all(&bin).unwrap();
        let bin = bin.join("sccache");
        let url = format!("file://{}", paddock_testkit::path::text(&base));
        let bad = install_from(&bin, &url, "t", "tar.gz", &"0".repeat(64), &e).unwrap_err();
        assert!(bad.contains("checksum mismatch"), "{bad}");
        assert!(!bin.try_exists().unwrap(), "nothing is put in place");
        install_from(&bin, &url, "t", "tar.gz", &sum, &e).unwrap();
        assert!(paddock_testkit::path::is_file(&bin));
        assert_eq!(version_of(&bin, &e).as_deref(), Ok(SCCACHE_VERSION));
    }

    /// ER-33 and ER-47: cc-rs wraps `clang-cl` in whatever `RUSTC_WRAPPER` names when its file name is `sccache`, and sccache 0.19 answers
    /// "Compiler not supported" for `clang-cl`. The stand-in `sccache` fails for `clang-cl` the same way; the shim must send that one compile
    /// past it and nothing else.
    #[cfg(unix)]
    mod shim {
        use super::super::*;
        use paddock_testkit::{Actions, Case, Installed, StandIn};

        struct Rig {
            _d: tempfile::TempDir,
            sccache: Installed,
            compilers: Vec<Installed>,
            path: String,
            /// A server "running" on a port of its own, which the shim finds before it hands a rustc compile to sccache.
            listener: std::net::TcpListener,
        }

        fn rig() -> Rig {
            let d = tempfile::tempdir().unwrap();
            let dir = |n: &str| {
                let p = d.path().join(n);
                std::fs::create_dir(&p).unwrap();
                p
            };
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let sccache = StandIn::new(&dir("a"), "sccache")
                // It takes every compile; the test reads which ones came.
                .answers(Actions::new())
                .when_args(&["clang-cl"], Actions::new().stderr("Compiler not supported").exit(1))
                .records_args()
                .install()
                .unwrap();
            let compilers: Vec<Installed> = ["clang-cl", "clang", "cc"]
                .iter()
                .map(|n| StandIn::new(&dir(n), n).records_args().install().unwrap())
                .collect();
            let path = compilers
                .iter()
                .map(|c| c.dir().display().to_string())
                .collect::<Vec<_>>()
                .join(":");
            write_shim(sccache.program()).unwrap();
            Rig {
                _d: d,
                sccache,
                compilers,
                path,
                listener,
            }
        }

        impl Rig {
            fn shim(&self) -> PathBuf {
                rustc_wrapper_for(self.sccache.program())
            }

            fn run(&self, args: &[&str]) -> bool {
                let ran = ToolCall::new(self.shim().to_string_lossy())
                    .args(args.iter().copied())
                    .env("PATH", format!("{}:/usr/bin:/bin", self.path))
                    .env("SCCACHE_SERVER_PORT", self.listener.local_addr().unwrap().port().to_string())
                    .run(&HashMap::new(), &mut std::io::sink())
                    .unwrap();
                ran.success
            }

            fn seen(&self, which: &str) -> usize {
                let calls = |i: &Installed| i.calls().unwrap().len();
                match which {
                    "sccache" => calls(&self.sccache),
                    other => calls(self.compilers.iter().find(|c| c.dir().ends_with(other)).unwrap()),
                }
            }
        }

        #[test]
        fn the_shim_is_named_sccache_so_native_c_stays_cached_and_runs_the_msvc_compilers_directly() {
            let r = rig();
            assert_eq!(r.shim().file_stem().unwrap(), "sccache");
            // The cross compile cc-rs wraps: run directly, never through sccache.
            for (compiler, args) in [
                ("clang-cl", vec!["clang-cl", "/c", "/Users/x/ring.c"]),
                ("clang", vec!["clang", "--target=x86_64-pc-windows-msvc", "-c", "/Users/x/ring.c"]),
            ] {
                assert!(r.run(&args), "{args:?}");
                assert!(r.seen(compiler) >= 1, "{compiler} did not run");
            }
            assert_eq!(r.seen("sccache"), 0, "a Windows C compile reached sccache");
            // Native C and rustc: sccache gets them, whole.
            assert!(r.run(&["cc", "-c", "/Users/x/sqlite3.c"]));
            assert!(r.run(&["rustc", "--version"]));
            assert!(r.run(&["/some/where/rustc", "--target", "x86_64-pc-windows-msvc"]));
            let calls = r.sccache.calls().unwrap();
            assert_eq!(calls.len(), 3, "{calls:?}");
            assert_eq!(calls[0][0], "cc");
            assert_eq!(calls[2], ["/some/where/rustc", "--target", "x86_64-pc-windows-msvc"]);
            assert_eq!(r.seen("cc"), 0, "native C ran past sccache");
        }

        /// sccache hashes every `CARGO_*` variable of a compile into its key, and CI's jobs have `CARGO_INCREMENTAL=0` and
        /// `CARGO_TERM_COLOR=always` (setup-rust, the workflows). The shim gives sccache those two for a rustc compile, whatever the
        /// caller's environment, so a local key equals CI's; cargo's own environment, and so its output and incremental builds, is not
        /// changed (measured 2026-11-26: with them 166 of 308 keys were CI's stored entries, without 0).
        #[test]
        fn a_rustc_compile_reaches_sccache_with_the_cargo_variables_ci_hashes() {
            let d = tempfile::tempdir().unwrap();
            let dir = d.path().join("a");
            std::fs::create_dir(&dir).unwrap();
            let sccache = StandIn::new(&dir, "sccache")
                .records_env(&["CARGO_INCREMENTAL", "CARGO_TERM_COLOR"])
                .install()
                .unwrap();
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            write_shim(sccache.program()).unwrap();
            let shim = rustc_wrapper_for(sccache.program());
            let call = |args: &[&str], envs: &[(&str, &str)]| {
                let mut c = ToolCall::new(shim.to_string_lossy()).args(args.iter().copied());
                for (k, v) in envs {
                    c = c.env(*k, *v);
                }
                let port = listener.local_addr().unwrap().port().to_string();
                assert!(
                    c.env("PATH", "/usr/bin:/bin")
                        .env("SCCACHE_SERVER_PORT", port)
                        .run(&HashMap::new(), &mut std::io::sink())
                        .unwrap()
                        .success
                );
            };
            call(&["rustc", "--version"], &[]);
            call(&["/x/rustc", "-vV"], &[("CARGO_INCREMENTAL", "1"), ("CARGO_TERM_COLOR", "never")]);
            call(&["cc", "-c", "a.c"], &[]);
            let seen = sccache.invocations().unwrap();
            let var = |i: usize, k: &str| seen[i].env.iter().find(|(n, _)| n == k).and_then(|(_, v)| v.clone());
            for i in [0, 1] {
                assert_eq!(var(i, "CARGO_INCREMENTAL").as_deref(), Some("0"), "{seen:?}");
                assert_eq!(var(i, "CARGO_TERM_COLOR").as_deref(), Some("always"), "{seen:?}");
            }
            assert_eq!(var(2, "CARGO_INCREMENTAL"), None, "a C compile keeps the caller's environment");
        }

        /// A rustc compile in a fresh shell (nothing but a PATH): with our server up it goes through sccache; with none up the shim asks
        /// the recorded launcher to start ours (never sccache's own auto-start, which would run with the caller's environment) and,
        /// still none, or no launcher, runs rustc itself, so a build never fails because of the cache.
        struct Fresh {
            _d: tempfile::TempDir,
            sccache: Installed,
            rustc: Installed,
            dev: Installed,
            shim: PathBuf,
            run: PathBuf,
        }

        fn fresh() -> Fresh {
            fresh_with_dev(|dev| dev)
        }

        /// [`fresh`] with the stand-in launcher shaped by `shape` (a test that needs it to hold or to answer in a special way).
        fn fresh_with_dev(shape: impl FnOnce(StandIn) -> StandIn) -> Fresh {
            let d = tempfile::tempdir().unwrap();
            // The tool cache's layout: <home>/tools/sccache/<version>/{sccache,<key>/shim/sccache} and <home>/sccache-run.
            let home = d.path().join("home");
            let bin_dir = home.join("tools").join("sccache").join("0.22.0");
            let run = home.join("sccache-run");
            std::fs::create_dir_all(&bin_dir).unwrap();
            std::fs::create_dir_all(&run).unwrap();
            let other = |n: &str| {
                let p = d.path().join(n);
                std::fs::create_dir(&p).unwrap();
                p
            };
            let sccache = StandIn::new(&bin_dir, "sccache").records_args().install().unwrap();
            let rustc = StandIn::new(&other("r"), "rustc").records_args().install().unwrap();
            let dev = shape(StandIn::new(&other("d"), "paddock-dev").records_args()).install().unwrap();
            write_shim(sccache.program()).unwrap();
            let shim = rustc_wrapper_for(sccache.program());
            Fresh {
                _d: d,
                sccache,
                rustc,
                dev,
                shim,
                run,
            }
        }

        impl Fresh {
            /// One `rustc` compile the way cargo calls the wrapper, in a shell with no variable but PATH and the port.
            fn compile(&self, port: u16) -> bool {
                self.compile_output(port).success
            }

            /// [`Fresh::compile`] with the whole result (the shim's own words are on its stderr).
            fn compile_output(&self, port: u16) -> crate::ci_tool::Ran {
                self.call(port, &[self.rustc.program().to_string_lossy().as_ref(), "--crate-name", "x"])
            }

            /// The wrapper called with `args`, in the same shell.
            fn call(&self, port: u16, args: &[&str]) -> crate::ci_tool::Ran {
                ToolCall::new(self.shim.to_string_lossy())
                    .args(args.iter().copied())
                    .env("PATH", "/usr/bin:/bin")
                    .env("SCCACHE_SERVER_PORT", port.to_string())
                    .run(&HashMap::new(), &mut std::io::sink())
                    .unwrap()
            }
        }

        #[test]
        fn a_compile_in_a_fresh_shell_goes_through_sccache_when_our_server_is_up() {
            let f = fresh();
            let up = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            assert!(f.compile(up.local_addr().unwrap().port()));
            assert_eq!(f.sccache.calls().unwrap().len(), 1, "sccache got the compile");
            assert_eq!(f.rustc.calls().unwrap().len(), 0, "rustc was not run past it");
            assert_eq!(f.dev.calls().unwrap().len(), 0, "nothing to start");
        }

        /// The shim of a release starts its server through the copy of the tool beside its own sccache, not through the launcher the run
        /// folder names (the primary checkout's old `./dev`, which pins an older release).
        #[test]
        fn with_no_server_the_shim_starts_through_its_own_release_launcher_and_not_the_recorded_one() {
            let f = fresh();
            std::fs::write(f.run.join("launcher"), f.dev.program().to_string_lossy().as_bytes()).unwrap();
            let own = launch_for(f.sccache.program());
            let own = StandIn::new(own.parent().unwrap(), "launch").records_args().install().unwrap();
            assert!(f.compile(super::free_port()), "the build never fails because the cache is down");
            assert_eq!(
                own.calls().unwrap(),
                [["sccache", "env"]],
                "the release's own launcher started the server"
            );
            assert_eq!(
                f.dev.calls().unwrap().len(),
                0,
                "positive control: the recorded launcher was not used"
            );
        }

        #[test]
        fn with_no_server_the_recorded_launcher_starts_ours_once_and_a_server_that_stays_down_means_plain_rustc() {
            let f = fresh();
            std::fs::write(f.run.join("launcher"), f.dev.program().to_string_lossy().as_bytes()).unwrap();
            let down = super::free_port(); // a port nothing listens on and nobody else is given
            assert!(f.compile(down), "the build never fails because the cache is down");
            assert_eq!(
                f.dev.calls().unwrap(),
                [["sccache", "env"]],
                "our launcher, no auto-start of sccache's own"
            );
            assert_eq!(
                f.sccache.calls().unwrap().len(),
                0,
                "never a bare sccache client with nobody listening"
            );
            assert_eq!(f.rustc.calls().unwrap().len(), 1, "plain rustc ran the compile");
            assert!(!f.run.join("start.lock").try_exists().unwrap(), "the start lock is released");
        }

        /// A C compile asks what a rustc compile asks. sccache's own start would put a server below the step that compiles, with the step's
        /// marks and the caller's environment, and the step's end would end it.
        #[test]
        fn a_c_compile_with_no_server_starts_ours_or_runs_the_compiler_itself() {
            let f = fresh();
            let cc = StandIn::new(f.dev.dir(), "cc").records_args().install().unwrap();
            std::fs::write(f.run.join("launcher"), f.dev.program().to_string_lossy().as_bytes()).unwrap();
            let compile = [cc.program().to_string_lossy().into_owned(), "-c".into(), "x.c".into()];
            let compile = compile.each_ref().map(String::as_str);
            assert!(f.call(super::free_port(), &compile).success);
            assert_eq!(f.dev.calls().unwrap(), [["sccache", "env"]], "our launcher is asked");
            assert_eq!(
                f.sccache.calls().unwrap(),
                Vec::<Vec<String>>::new(),
                "sccache is not, so it starts nothing"
            );
            assert_eq!(cc.calls().unwrap(), [["-c", "x.c"]], "the compiler ran");
            // Positive control: with a server the compile goes to sccache, whole.
            let up = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            assert!(f.call(up.local_addr().unwrap().port(), &compile).success);
            assert_eq!(f.sccache.calls().unwrap(), [compile]);
        }

        /// When no server comes up, a person reads once why, and not in a call whose words cargo drops.
        #[test]
        fn a_server_that_does_not_come_up_is_said_once_with_the_launchers_reason() {
            let f = fresh_with_dev(|dev| dev.stderr("starting\nthe cache folder is not writable\n"));
            std::fs::write(f.run.join("launcher"), f.dev.program().to_string_lossy().as_bytes()).unwrap();
            let down = super::free_port();
            assert_eq!(
                f.call(down, &[&f.rustc.program().to_string_lossy(), "-vV"]).stderr,
                "",
                "cargo drops these words"
            );
            let first = f.compile_output(down).stderr;
            assert!(
                first.contains("the cache folder is not writable") && first.contains("./dev sccache restart") && first.lines().count() == 1,
                "{first}"
            );
            assert_eq!(f.compile_output(down).stderr, "", "said once");
        }

        /// What a person asks of `sccache` itself is no compile: it reaches the program with nobody listening too, and starts nothing.
        #[test]
        fn an_option_of_sccache_itself_is_handed_on_without_a_server() {
            let f = fresh();
            std::fs::write(f.run.join("launcher"), f.dev.program().to_string_lossy().as_bytes()).unwrap();
            assert!(f.call(super::free_port(), &["--show-stats"]).success);
            assert_eq!(f.sccache.calls().unwrap(), [["--show-stats"]]);
            assert_eq!(f.dev.calls().unwrap(), Vec::<Vec<String>>::new(), "no server is started for it");
        }

        /// Live-loss repro (case 6, reviewed ADR 0136 rev. 2): the shim removes a `start.lock` older than two minutes
        /// whatever holds it (`find -mmin +2 ... rmdir`). A start of the server that takes longer (the launcher installs the pinned
        /// sccache on demand) loses its lock to the next compile, which starts the launcher a second time. The holder here is a real
        /// shim run whose launcher stand-in is up and waits for a file; the age is injected by backdating the lock's mtime, so
        /// nothing waits for two real minutes (ER-12). The consequence in the ADR is small (a second start fails on the port); this
        /// test pins only that a live holder keeps its lock.
        #[test]
        fn a_start_that_is_still_running_keeps_its_lock_whatever_its_age() {
            let d_release = tempfile::tempdir().unwrap();
            let (started, release) = (d_release.path().join("started"), d_release.path().join("release"));
            let f = fresh_with_dev(|dev| {
                dev.when(
                    &Case::new().file_missing(&started),
                    Actions::new().writes(&started, "up").waits_for_file(&release.to_string_lossy()),
                )
            });
            std::fs::write(f.run.join("launcher"), f.dev.program().to_string_lossy().as_bytes()).unwrap();
            let down = super::free_port();
            // Compile 1 starts the launcher and holds `start.lock` while the launcher runs.
            #[expect(
                clippy::disallowed_methods,
                reason = "a test runs the shim under test as a child it waits for by its handle"
            )]
            let mut first = std::process::Command::new(&f.shim)
                .args([f.rustc.program().to_string_lossy().as_ref(), "--crate-name", "x"])
                .env("PATH", "/usr/bin:/bin")
                .env("SCCACHE_SERVER_PORT", down.to_string())
                .spawn()
                .unwrap();
            paddock_testkit::wait_for("the first start to be running", || started.try_exists().unwrap().then_some(()));
            let lock = f.run.join("start.lock");
            assert!(paddock_testkit::path::is_dir(&lock), "premise: the running start holds the lock");
            // Three minutes pass (injected): the start is still running.
            let three_min_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(180);
            std::fs::File::open(&lock).unwrap().set_modified(three_min_ago).unwrap();
            // Compile 2 arrives.
            assert!(f.compile(down));
            let starts = f.dev.calls().unwrap().len();
            std::fs::write(&release, "go").unwrap();
            assert!(first.wait().unwrap().success());
            assert_eq!(
                starts, 1,
                "a second compile took the lock of a start that was still running and started the launcher again"
            );
        }

        #[test]
        fn with_no_server_and_no_launcher_the_compile_runs_plain_rustc() {
            let f = fresh();
            let down = super::free_port(); // a port nothing listens on and nobody else is given
            let ran = f.compile_output(down);
            assert!(ran.success && ran.stderr.contains("there is no launcher"), "{}", ran.stderr);
            assert_eq!(f.rustc.calls().unwrap().len(), 1);
            assert_eq!(f.sccache.calls().unwrap().len(), 0);
        }

        #[test]
        fn a_start_that_another_compile_holds_is_not_repeated() {
            let f = fresh();
            std::fs::write(f.run.join("launcher"), f.dev.program().to_string_lossy().as_bytes()).unwrap();
            std::fs::create_dir(f.run.join("start.lock")).unwrap();
            let down = super::free_port(); // a port nothing listens on and nobody else is given
            assert!(f.compile(down));
            assert_eq!(
                f.dev.calls().unwrap().len(),
                0,
                "the holder starts it; this compile runs plain rustc"
            );
            assert_eq!(f.rustc.calls().unwrap().len(), 1);
        }

        /// A lock whose recorded starter is gone (killed mid-start) is taken at once, not after two minutes; the compile that finds it
        /// starts the launcher. The pid is one no process can have (above the pid range of every supported OS).
        #[test]
        fn a_dead_starters_lock_is_taken() {
            let f = fresh();
            std::fs::write(f.run.join("launcher"), f.dev.program().to_string_lossy().as_bytes()).unwrap();
            let lock = f.run.join("start.lock");
            std::fs::create_dir(&lock).unwrap();
            std::fs::write(lock.join("pid"), "4294967294\n").unwrap();
            let down = super::free_port();
            assert!(f.compile(down));
            assert_eq!(f.dev.calls().unwrap().len(), 1, "the dead starter's lock was not taken");
            assert!(!lock.try_exists().unwrap(), "the taker releases the lock");
        }

        /// A lock without a pid file (an old shim's, or a start between `mkdir` and the pid) still goes by age, as before: two minutes.
        /// The age is injected by backdating the folder (ER-12).
        #[test]
        fn an_old_lock_without_a_pid_goes_after_two_minutes() {
            let f = fresh();
            std::fs::write(f.run.join("launcher"), f.dev.program().to_string_lossy().as_bytes()).unwrap();
            let lock = f.run.join("start.lock");
            std::fs::create_dir(&lock).unwrap();
            let down = super::free_port();
            assert!(f.compile(down));
            assert_eq!(f.dev.calls().unwrap().len(), 0, "a young lock without a pid is held");
            let three_min_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(180);
            std::fs::File::open(&lock).unwrap().set_modified(three_min_ago).unwrap();
            assert!(f.compile(down));
            assert_eq!(f.dev.calls().unwrap().len(), 1, "an old lock without a pid was not taken");
        }

        /// A live holder that keeps the lock for over two minutes (a long start, or a pid that another process reused after the
        /// starter died) makes every compile run plain rustc: the shim says so once, naming the holder, so the missed cache is not
        /// silent. The holder here is this test process; the age is injected by backdating the lock (ER-12).
        #[test]
        fn a_lock_held_over_two_minutes_by_a_live_process_is_said_once_with_its_pid() {
            let f = fresh();
            std::fs::write(f.run.join("launcher"), f.dev.program().to_string_lossy().as_bytes()).unwrap();
            let lock = f.run.join("start.lock");
            std::fs::create_dir(&lock).unwrap();
            let me = std::process::id();
            std::fs::write(lock.join("pid"), format!("{me}\n")).unwrap();
            let down = super::free_port();
            let young = f.compile_output(down);
            assert!(
                young.success && !young.stderr.contains("start lock"),
                "a young lock is silent: {}",
                young.stderr
            );
            let three_min_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(180);
            std::fs::File::open(&lock).unwrap().set_modified(three_min_ago).unwrap();
            let first = f.compile_output(down);
            assert!(first.success, "the compile still runs, uncached");
            assert!(
                first.stderr.contains("start lock") && first.stderr.contains(&format!("pid {me}")),
                "an old lock held by a live process says who holds it: {}",
                first.stderr
            );
            assert!(!f.compile_output(down).stderr.contains("start lock"), "said once");
            assert_eq!(f.dev.calls().unwrap().len(), 0, "the live holder keeps its lock");
        }

        /// Positive control: the stand-in sccache itself fails for `clang-cl`, so the test above can see the failure it guards.
        #[test]
        fn naming_sccache_itself_fails_the_clang_cl_compile() {
            let r = rig();
            let ran = ToolCall::new(r.sccache.program().to_string_lossy())
                .args(["clang-cl", "/c", "/Users/x/ring.c"])
                .run(&HashMap::new(), &mut std::io::sink())
                .unwrap();
            assert!(!ran.success && ran.stderr.contains("Compiler not supported"), "{ran:?}");
        }

        #[test]
        fn a_gate_never_writes_the_shim_and_a_missing_one_is_a_reason_with_a_next_step() {
            let d = tempfile::tempdir().unwrap();
            let bin = d.path().join("sccache");
            std::fs::write(&bin, "x").unwrap();
            let why = check_shim(&bin).unwrap_err();
            assert!(why.contains("Next: run `./dev sccache env`"), "{why}");
            assert!(!rustc_wrapper_for(&bin).try_exists().unwrap(), "the check wrote it");
            write_shim(&bin).unwrap();
            check_shim(&bin).unwrap();
            std::fs::write(rustc_wrapper_for(&bin), "#!/bin/sh\nexec old\n").unwrap();
            assert!(check_shim(&bin).is_err(), "an out-of-date shim is not accepted");
            let folder = d.path().join("other").join("sccache");
            std::fs::create_dir_all(rustc_wrapper_for(&folder)).unwrap();
            let why = check_shim(&folder).unwrap_err();
            assert!(why.contains("cannot be read") && !why.contains("missing"), "{why}");
        }
    }

    #[test]
    fn off_unix_the_wrapper_is_the_binary_itself_and_on_unix_a_shim_beside_it() {
        let bin = Path::new("/t/sccache/0.20.1/sccache");
        assert_eq!(shim_for(bin, false), bin);
        assert_eq!(shim_for(bin, true), shim_at(bin, &shim_text(bin)));
    }

    #[test]
    fn an_existing_wrapper_that_is_sccache_itself_is_declined_with_the_cc_rs_cause() {
        let e = env(&[("RUSTC_WRAPPER", "/opt/bin/sccache")]);
        let why = declined(&e).unwrap();
        assert!(
            why.contains("cc-rs") && why.contains("clang-cl") && why.contains("./dev sccache env"),
            "{why}"
        );
        let ours = declined(&env(&[("RUSTC_WRAPPER", "/t/sccache/0.20.1/shim/sccache")]));
        assert_eq!(ours, None, "our own shim is what this tool sets itself");
        // Positive control: another wrapper gets the short message.
        let other = declined(&env(&[("RUSTC_WRAPPER", "/opt/bin/other")])).unwrap();
        assert!(!other.contains("cc-rs"), "{other}");
    }

    /// A compile that finds no server hands the launcher what its step was given: [`Backend::build_vars`] names the folder of the first level,
    /// which is not the folder that this tool derives the levels from.
    #[test]
    fn a_step_that_names_our_wrapper_asks_for_the_same_cache_as_the_tool_that_prepared_it() {
        let ours = ("RUSTC_WRAPPER", "/t/sccache/0.22.0/0123456789ab/shim/sccache");
        let tier = crate::ci_setup_rust::s3_tier_of("/c/sccache");
        for dir in ["/c/sccache", tier.as_str()] {
            assert_eq!(cache_dir(&env(&[ours, ("SCCACHE_DIR", dir)])).unwrap(), "/c/sccache");
        }
        // Positive control: a folder that the person named is taken as it is.
        assert_eq!(cache_dir(&env(&[("SCCACHE_DIR", tier.as_str())])).unwrap(), tier);
    }

    /// The compile that finds no server may stand in a crate's own folder, which is no repository: the server gets the base folders that the last
    /// one had, or its entries would fit no other worktree for as long as it lives.
    #[cfg(unix)]
    #[test]
    fn a_server_started_from_outside_a_repository_keeps_the_base_folders_of_the_last_one() {
        let (h, e, _bin) = fake(0, None);
        let run = run_folder(&e).unwrap();
        std::fs::create_dir_all(&run).unwrap();
        std::fs::write(stamp_file(&run), "prefix=x\nbases=/v/wt/a:/v/wt/b\n").unwrap();
        let outside = h.path().join("registry");
        std::fs::create_dir_all(&outside).unwrap();
        let Outcome::Ready(ready) = prepare_in(&e, Install::Never, Some(&outside), &|_| {}) else {
            panic!("the fake server is ready")
        };
        assert!(
            ready.vars.contains(&("SCCACHE_BASEDIRS".into(), "/v/wt/a:/v/wt/b".into())),
            "{:?}",
            ready.vars
        );
        assert_eq!(
            stamp_bases(&std::fs::read_to_string(stamp_file(&run)).unwrap()),
            ["/v/wt/a", "/v/wt/b"]
        );
    }

    /// The shim policy was written for cc-rs 1.8 to 1.14 ([`CC_RANGE`]); a lockfile outside it needs its behaviour re-read first.
    fn cc_outside_range(lock: &str) -> Vec<String> {
        let doc: toml::Table = lock.parse().unwrap();
        let ((lo_major, lo_minor), (hi_major, hi_minor)) = CC_RANGE;
        doc.get("package")
            .and_then(|p| p.as_array())
            .into_iter()
            .flatten()
            .filter(|p| p.get("name").and_then(|n| n.as_str()) == Some("cc"))
            .filter_map(|p| p.get("version").and_then(|v| v.as_str()))
            .filter(|v| {
                let mut it = v.split('.').map(|n| n.parse::<u64>().unwrap_or(u64::MAX));
                let at = (it.next().unwrap_or(0), it.next().unwrap_or(0));
                !((lo_major, lo_minor) <= at && at <= (hi_major, hi_minor))
            })
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn the_range_check_sees_a_cc_outside_it() {
        let lock = |v: &str| format!("[[package]]\nname = \"cc\"\nversion = \"{v}\"\n");
        assert_eq!(cc_outside_range(&lock("1.15.0")), ["1.15.0"]);
        assert_eq!(cc_outside_range(&lock("1.7.9")), ["1.7.9"]);
        assert!(cc_outside_range(&lock("1.8.0")).is_empty() && cc_outside_range(&lock("1.14.0")).is_empty());
    }

    #[test]
    fn every_lockfile_of_the_repository_has_a_cc_inside_the_documented_range() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let listed = crate::git::git_text(&root, &["ls-files", "*Cargo.lock"]).expect("git lists the lockfiles");
        let locks: Vec<&str> = listed.lines().collect();
        assert!(locks.len() > 5, "the lockfiles were not found: {locks:?}");
        for l in locks {
            let text = std::fs::read_to_string(root.join(l)).unwrap();
            let out = cc_outside_range(&text);
            assert!(
                out.is_empty(),
                "{l} locks cc {out:?}, outside {CC_RANGE:?}: re-read local_sccache::shim_text against that cc-rs, then widen CC_RANGE"
            );
        }
    }

    /// A stand-in S3 health endpoint that answers exactly one connection with `status` (a blocking accept: nothing sleeps and nothing
    /// polls). Returns its port and the thread, which the test joins after the one check it is for.
    fn health_server(status: &'static str) -> (u16, std::thread::JoinHandle<()>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let thread = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let mut buf = [0u8; 256];
            let _ = c.read(&mut buf);
            let _ = c.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes());
        });
        (port, thread)
    }

    /// An environment with a credentials file of invented keys (mode 600) and the store at `port`.
    fn s3_env(home: &Path, port: u16) -> HashMap<String, String> {
        let file = home.join("sccache-s3.env");
        std::fs::write(&file, "AWS_ACCESS_KEY_ID=fake-id-1\nAWS_SECRET_ACCESS_KEY=fake-secret-1\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        env(&[
            ("PATH", "/usr/bin:/bin"),
            ("PADDOCK_SCCACHE_ENV_FILE", file.to_str().unwrap()),
            ("PADDOCK_SCCACHE_S3_ENDPOINT", format!("127.0.0.1:{port}").as_str()),
            ("SCCACHE_DIR", home.join("cache").to_str().unwrap()),
        ])
    }

    #[test]
    fn the_health_check_wants_a_2xx_answer_and_not_just_a_connect() {
        // curl on Windows cannot open a socket without SystemRoot (Winsock loads its providers from it): the child gets what the
        // caller has (ER-47), so the test's caller has it, as production's does. Without it every connect failed at once, "exit 7
        // after 0 ms", against a listener that was already bound (train 19 trial, run 8560).
        let mut e = env(&[("PATH", "/usr/bin:/bin")]);
        e.extend(
            paddock_proc::KEPT_ENV
                .iter()
                .filter(|k| **k != "PATH")
                .filter_map(|k| std::env::var(k).ok().map(|v| (k.to_string(), v))),
        );
        let probe = |port: u16| {
            s3_alive(
                &S3 {
                    bucket: "b".into(),
                    endpoint: format!("127.0.0.1:{port}"),
                    region: "auto".into(),
                    ssl: false,
                    prefix: "p".into(),
                },
                &e,
            )
        };
        let (up, served_up) = health_server("200 OK");
        let (half, served_half) = health_server("503 Service Unavailable");
        assert_eq!(probe(up), Ok(()));
        let why = probe(half).unwrap_err();
        assert!(why.contains("503"), "{why}");
        assert!(probe(free_port()).is_err(), "nothing listens there");
        served_up.join().unwrap();
        served_half.join().unwrap();
    }

    /// The default (user decision 2026-11-21): the local disk first, RustFS behind it, when the file is there and the store answers.
    #[test]
    fn the_default_is_the_local_disk_with_the_shared_store_behind_it() {
        let home = tempfile::tempdir().unwrap();
        let e = s3_env(home.path(), 1);
        let (b, why) = choose(&e, &|_| Ok(())).unwrap();
        assert_eq!(why, None);
        let Backend::Tiered { dir, s3, .. } = &b else {
            panic!("expected the tiered backend, got {b:?}")
        };
        assert_eq!(
            dir,
            &format!("{}-s3", home.path().join("cache").display()),
            "a sibling folder, never the plain one"
        );
        assert_eq!((s3.bucket.as_str(), s3.endpoint.as_str()), (DEFAULT_S3_BUCKET, "127.0.0.1:1"));
        let server: HashMap<_, _> = b.vars().into_iter().collect();
        assert_eq!(server["SCCACHE_MULTILEVEL_CHAIN"], "disk,s3");
        assert_eq!(server["SCCACHE_MULTILEVEL_WRITE_ERROR_POLICY"], "l0");
        // The builds see the disk only: no chain, no bucket, no key (a server a later rustc starts serves from the disk).
        let build: Vec<String> = b.build_vars().into_iter().map(|(k, _)| k).collect();
        assert_eq!(build, ["SCCACHE_DIR", "SCCACHE_CACHE_SIZE"]);
        let all = format!("{:?}{:?}", b.vars(), b.build_vars());
        assert!(!all.contains("fake-"), "a key is never a setting: {all}");
        // The explicit choices are as asked, and never ask the store.
        for (name, want_local) in [("local", true), ("s3", false)] {
            let mut e2 = e.clone();
            e2.insert("PADDOCK_SCCACHE_BACKEND".into(), name.into());
            e2.insert("PADDOCK_SCCACHE_S3_BUCKET".into(), "b".into());
            let (b2, why2) = choose(&e2, &|_| panic!("the store is not asked for `{name}`")).unwrap();
            assert_eq!((matches!(b2, Backend::Local { .. }), why2), (want_local, None));
        }
    }

    #[test]
    fn without_the_credentials_file_or_with_a_store_that_is_down_the_disk_is_used_and_the_cause_is_named() {
        let home = tempfile::tempdir().unwrap();
        // No file: a choice, said as a notice.
        let none = env(&[
            ("PADDOCK_SCCACHE_ENV_FILE", home.path().join("absent.env").to_str().unwrap()),
            ("SCCACHE_DIR", "/c"),
        ]);
        let (b, f) = choose(&none, &|_| panic!("no credentials, so the store is not asked")).unwrap();
        assert!(matches!(b, Backend::Local { .. }));
        let f = f.unwrap();
        assert!(!f.warn && f.why.contains("no S3 credentials"), "{f:?}");
        // A file but a store that does not answer: a warning that carries the probe's cause.
        let e = s3_env(home.path(), 1);
        let (b, f) = choose(&e, &|_| Err("the S3 health check http://x answered `HTTP/1.1 503`, not 2xx".into())).unwrap();
        assert!(matches!(b, Backend::Local { .. }));
        let f = f.unwrap();
        assert!(f.warn && f.why.contains("503"), "{f:?}");
        assert!(!format!("{f:?}").contains("fake-"), "a key is never in a cause");
        // A file others can read is refused with its next step, and the disk is used.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file = e["PADDOCK_SCCACHE_ENV_FILE"].clone();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
            let (b, f) = choose(&e, &|_| Ok(())).unwrap();
            assert!(matches!(b, Backend::Local { .. }));
            assert!(f.unwrap().why.contains("chmod 600"));
        }
    }

    /// `eval "$(./dev sccache env)"` with and without the config file, against a stand-in store and a stand-in sccache.
    #[cfg(unix)]
    #[test]
    fn sccache_env_uses_the_shared_store_when_the_file_is_there_and_the_disk_alone_when_not() {
        let chain = format!(
            "{MULTILEVEL_LOCATION}\n  L0 (disk)                     Local disk: \"{{env:SCCACHE_DIR}}\"\n  L1 (s3)                       s3, name: {{env:SCCACHE_BUCKET}}, prefix: /{{env:SCCACHE_S3_KEY_PREFIX}}/"
        );
        let (home, mut e, bin) = fake(0, Some(&chain));
        let (port, served) = health_server("200 OK");
        e.extend(s3_env(home.path(), port));
        let Outcome::Ready(ready) = prepare(&e, Install::Never) else {
            panic!("not ready")
        };
        let dir = |r: &Ready| r.vars.iter().find(|(k, _)| k == "SCCACHE_DIR").map(|(_, v)| v.clone()).unwrap();
        assert!(dir(&ready).ends_with("cache-s3"), "{ready:?}");
        let lines = shell_lines(&ready).join("\n");
        assert!(
            !lines.contains("fake-") && !lines.contains("AWS_ACCESS") && !lines.contains("AWS_SECRET"),
            "the keys go to the server only: {lines}"
        );
        assert!(calls(&bin).contains(&"--start-server".to_string()));
        served.join().unwrap();
        // Without the file: the plain disk folder, no failure.
        let (_h2, mut e2, _bin2) = fake(0, None);
        e2.insert(
            "PADDOCK_SCCACHE_ENV_FILE".into(),
            _h2.path().join("absent.env").display().to_string(),
        );
        let Outcome::Ready(plain) = prepare(&e2, Install::Never) else {
            panic!("not ready")
        };
        assert!(dir(&plain).ends_with("cache"), "{plain:?}");
    }

    /// The part of a two-level server's `--show-adv-stats` that comes before the cache location, as sccache 0.19.0 prints it
    /// (measured on a running server, 2026-11-22): the per-level counter lines, which start with the same labels as the level
    /// description lines further down. A fixture without them cannot tell a reader of the descriptions from a reader of the counters.
    const CHAIN_COUNTERS: &str = "Unsupported compiler calls            0\nAverage cache write               0.038 s\nMulti-level cache levels              2\n  L0 (disk) hits                      0\n  L0 (disk) misses                  179\n  L0 (disk) hit rate               0.00 %\n  L0 (disk) writes                  179\n  L0 (disk) write failures            0\n  L0 (disk) backfills from            0\n  L0 (disk) backfills to              0\n  L0 (disk) avg cache write       0.000 s\n  L0 (disk) avg cache read hit    0.000 s\n  L1 (s3) hits                        0\n  L1 (s3) misses                    179\n  L1 (s3) hit rate                 0.00 %\n  L1 (s3) writes                    179\n  L1 (s3) write failures              0\n  L1 (s3) backfills from              0\n  L1 (s3) backfills to                0\n  L1 (s3) avg cache write         0.052 s\n  L1 (s3) avg cache read hit      0.000 s\n\nNon-cacheable reasons:\nincremental                          17\n\n";

    /// The stats of a server started with the two-level chain, as sccache 0.19.0 prints them (measured): the counters, then the
    /// location line, then one description line per level.
    fn chain_stats(l0_dir: &str, bucket: &str, prefix: &str) -> String {
        format!(
            "{CHAIN_COUNTERS}Cache location                  Multi-level (2 levels)\n  L0 (disk)                     Local disk: \"{l0_dir}\"\n  L1 (s3)                       s3, name: {bucket}, prefix: /{prefix}/\nEffective cache mode            ReadWrite\n"
        )
    }

    /// A multi-level server is ours only when its disk folder, bucket and prefix are ours (ER-33): the location line alone names no setup.
    #[test]
    fn a_two_level_server_is_ours_only_with_this_folder_bucket_and_prefix() {
        let home = tempfile::tempdir().unwrap();
        let e = s3_env(home.path(), 1);
        let (b, _) = choose(&e, &|_| Ok(())).unwrap();
        let Backend::Tiered { dir, s3, .. } = &b else {
            panic!("tiered expected")
        };
        assert!(
            b.matches_stats(&chain_stats(dir, &s3.bucket, &s3.prefix)),
            "the control: all three are ours"
        );
        assert!(
            !b.matches_stats(&chain_stats("/elsewhere", &s3.bucket, &s3.prefix)),
            "another disk folder"
        );
        assert!(!b.matches_stats(&chain_stats(dir, "other-bucket", &s3.prefix)), "another bucket");
        assert!(!b.matches_stats(&chain_stats(dir, &s3.bucket, "other")), "another prefix");
        assert!(
            !b.matches_stats(&format!("{CHAIN_COUNTERS}Cache location                  Multi-level (2 levels)\n")),
            "the location line alone says nothing"
        );
        assert!(
            !b.matches_stats(&format!("{CHAIN_COUNTERS}Cache location                  Multi-level (2 levels)\n  L0 (disk)                     Local disk: \"{dir}\"\n  L1 (redis)                    Redis: x\n")),
            "another second level"
        );
    }

    /// RustFS was down at the first `sccache env`, so a plain-disk server was started; once it is back the next call replaces that server
    /// (it is this tool's own: its folder is the plain one this tool uses) instead of leaving every build uncached for good.
    #[cfg(unix)]
    #[test]
    fn a_plain_disk_server_started_while_the_store_was_down_is_kept_and_warned_about_when_it_is_back() {
        use paddock_testkit::{Actions, Case, StandIn};
        let home = tempfile::tempdir().unwrap();
        let mut e = s3_env(home.path(), free_port());
        e.insert("PADDOCK_DEV_HOME".into(), home.path().to_str().unwrap().into());
        e.insert("PATH".into(), "/usr/bin:/bin".into());
        e.insert("SCCACHE_SERVER_PORT".into(), free_port().to_string());
        let plain = home.path().join("cache").display().to_string();
        let bin = install_path(&e).unwrap();
        let dir = bin.parent().unwrap();
        std::fs::create_dir_all(dir).unwrap();
        let stopped = dir.join("stopped");
        let rw = |a: Actions| a.stdout("Effective cache mode            ReadWrite");
        let installed = StandIn::new(dir, "sccache")
            .records_args()
            .stdout("sccache 0.22.0")
            .when_args(&["--start-server"], Actions::new())
            .when_args(&["--stop-server"], Actions::new().writes(&stopped, ""))
            .when(
                &Case::new().args_start_with(&["--show-adv-stats"]).file_missing(&stopped),
                rw(Actions::new().stdout_with(&format!("Cache location                  Local disk: \"{plain}\""))),
            )
            .when(
                &Case::new().args_start_with(&["--show-adv-stats"]).file_exists(&stopped),
                rw(Actions::new()
                    .stdout_with(&format!("{CHAIN_COUNTERS}Cache location                  Multi-level (2 levels)"))
                    .stdout_with("  L0 (disk)                     Local disk: \"{env:SCCACHE_DIR}\"")
                    .stdout_with("  L1 (s3)                       s3, name: {env:SCCACHE_BUCKET}, prefix: /{env:SCCACHE_S3_KEY_PREFIX}/")),
            )
            .install()
            .unwrap();
        write_shim(installed.program()).unwrap();
        let dir_of = |o: &Outcome| match o {
            Outcome::Ready(r) => r.vars.iter().find(|(k, _)| k == "SCCACHE_DIR").map(|(_, v)| v.clone()).unwrap(),
            other => panic!("not ready: {other:?}"),
        };
        // 1. The store is down: the plain disk, and a server on it.
        assert_eq!(dir_of(&prepare(&e, Install::Never)), plain);
        assert!(!calls(&installed).contains(&"--stop-server".to_string()));
        // 2. The store is back: the plain server is NOT stopped by a gate or a check (user decision 723); one warning names the mismatch and
        // `./dev sccache restart`.
        let (port, served) = health_server("200 OK");
        e.insert("PADDOCK_SCCACHE_S3_ENDPOINT".into(), format!("127.0.0.1:{port}"));
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        e.insert("SCCACHE_SERVER_PORT".into(), listener.local_addr().unwrap().port().to_string());
        let (up, said) = prepare_say(&e, Install::OnDemand);
        assert!(matches!(up, Outcome::Ready(_)), "{up:?}");
        assert!(
            !calls(&installed).contains(&"--stop-server".to_string()),
            "no stop: {:?}",
            calls(&installed)
        );
        assert!(
            said.iter()
                .any(|l| l.contains("plain local disk") && l.contains("./dev sccache restart")),
            "{said:?}"
        );
        drop(listener);
        served.join().unwrap();
    }

    /// The store's endpoint and bucket may come from the credentials file (optional `PADDOCK_SCCACHE_S3_ENDPOINT` and
    /// `PADDOCK_SCCACHE_S3_BUCKET` lines), after the environment and before the defaults.
    #[test]
    fn the_credentials_file_may_name_the_store_and_the_environment_wins() {
        let home = tempfile::tempdir().unwrap();
        let mut e = s3_env(home.path(), 1);
        e.remove("PADDOCK_SCCACHE_S3_ENDPOINT");
        let file = e["PADDOCK_SCCACHE_ENV_FILE"].clone();
        let keys = std::fs::read_to_string(&file).unwrap();
        std::fs::write(
            &file,
            format!("{keys}PADDOCK_SCCACHE_S3_ENDPOINT=http://198.51.100.7:9000\nPADDOCK_SCCACHE_S3_BUCKET=from-file\nOTHER=ignored\n"),
        )
        .unwrap();
        let store = |e: &HashMap<String, String>| match choose(e, &|_| Ok(())).unwrap().0 {
            Backend::Tiered { s3, .. } => (s3.endpoint, s3.bucket),
            other => panic!("expected the tiered backend, got {other:?}"),
        };
        assert_eq!(
            store(&e),
            ("198.51.100.7:9000".to_string(), "from-file".to_string()),
            "the file names the store"
        );
        e.insert("PADDOCK_SCCACHE_S3_BUCKET".into(), "from-env".into());
        assert_eq!(store(&e).1, "from-env", "the environment outranks the file");
        // Neither the environment nor the file: the bucket has a default; the endpoint has none, so the run is the local disk and the
        // warning names the variable and where to set it (ER-62).
        std::fs::write(&file, keys).unwrap();
        e.remove("PADDOCK_SCCACHE_S3_BUCKET");
        let (backend, fallback) = choose(&e, &|_| Ok(())).unwrap();
        assert!(matches!(backend, Backend::Local { .. }), "{backend:?}");
        let f = fallback.expect("a fallback cause");
        assert!(
            f.warn && f.why.contains("PADDOCK_SCCACHE_S3_ENDPOINT is not set") && f.why.contains("sccache-s3.env"),
            "{f:?}"
        );
        assert_eq!(DEFAULT_S3_BUCKET, "sccache-paddock");
    }

    /// The key file is the machine's declared key: a stray `AWS_*` in the caller's shell (another project's login) never outranks it, and
    /// is said once; with no file the caller's variables are still used.
    #[test]
    fn the_key_files_keys_outrank_the_callers_aws_variables() {
        let home = tempfile::tempdir().unwrap();
        let mut e = s3_env(home.path(), 1);
        e.insert("AWS_ACCESS_KEY_ID".into(), "stray-id".into());
        e.insert("AWS_SECRET_ACCESS_KEY".into(), "stray-secret".into());
        let c = read_creds(&e).unwrap();
        assert_eq!(
            c.pairs(),
            [
                ("AWS_ACCESS_KEY_ID".to_string(), "fake-id-1".to_string()),
                ("AWS_SECRET_ACCESS_KEY".to_string(), "fake-secret-1".to_string())
            ]
        );
        assert!(c.env_ignored(), "the stray variables are said to be ignored");
        assert!(!format!("{c:?}").contains("stray"), "no value in Debug");
        let mut none = e.clone();
        none.insert(
            "PADDOCK_SCCACHE_ENV_FILE".into(),
            home.path().join("absent.env").display().to_string(),
        );
        let c = read_creds(&none).unwrap();
        assert_eq!(
            c.pairs()[0],
            ("AWS_ACCESS_KEY_ID".to_string(), "stray-id".to_string()),
            "no file: the caller's variables"
        );
        assert!(!c.env_ignored());
    }

    /// The keys reach the server's start call and nothing else.
    #[test]
    fn the_keys_reach_the_servers_environment_only() {
        let home = tempfile::tempdir().unwrap();
        let e = s3_env(home.path(), 1);
        let (b, _) = choose(&e, &|_| Ok(())).unwrap();
        let creds = read_creds(&e).unwrap();
        let server = Server {
            bin: Path::new("/h/tools/sccache/0.20.1/sccache"),
            run: Path::new("/h/sccache-run"),
            backend: &b,
            creds: Some(&creds),
            log_level: "warn".into(),
            basedirs: Vec::new(),
        };
        let child = server.call("--start-server").child_env(&env(&[("PATH", "/usr/bin")]));
        assert_eq!(last(&child, "AWS_ACCESS_KEY_ID").as_deref(), Some("fake-id-1"));
        assert_eq!(last(&child, "SCCACHE_MULTILEVEL_CHAIN").as_deref(), Some("disk,s3"));
        assert_eq!(last(&child, "AWS_EC2_METADATA_DISABLED").as_deref(), Some("true"));
        assert!(!format!("{creds:?}").contains("fake-"), "Debug masks the keys");
    }

    #[test]
    fn the_server_and_the_build_get_the_checkout_as_a_base_folder_and_keep_the_manifest_paths_verbatim() {
        let roots = vec![
            "/v/wt/a".to_string(),
            "/v/wt/b/".to_string(),
            "/v/wt/a".to_string(),
            "rel/c".to_string(),
            String::new(),
        ];
        let vars = basedir_vars(&roots, false);
        assert_eq!(
            vars,
            [
                ("SCCACHE_BASEDIRS".to_string(), "/v/wt/a:/v/wt/b".to_string()),
                (
                    "SCCACHE_BASEDIRS_VERBATIM_ENV_DEPS".to_string(),
                    "CARGO_MANIFEST_DIR,CARGO_MANIFEST_PATH".to_string()
                )
            ],
            "absolute, once each, no trailing slash, ':' on a unix host; a relative path would stop the server from starting"
        );
        // The build's variables and the server's own start carry both.
        let local = backend(&env(&[("SCCACHE_DIR", "/c"), ("PADDOCK_SCCACHE_BACKEND", "local")])).unwrap();
        let build = ready_vars(Path::new("/b/sccache"), &local, &vars);
        assert!(
            build.iter().any(|(k, v)| k == "SCCACHE_BASEDIRS" && v == "/v/wt/a:/v/wt/b"),
            "{build:?}"
        );
        assert!(build.iter().any(|(k, _)| k == "SCCACHE_BASEDIRS_VERBATIM_ENV_DEPS"), "{build:?}");
        let server = Server {
            bin: Path::new("/b/sccache"),
            run: Path::new("/h/run"),
            backend: &local,
            creds: None,
            log_level: "warn".into(),
            basedirs: vars,
        };
        let child = server.call("--start-server").child_env(&env(&[("PATH", "/usr/bin")]));
        assert_eq!(last(&child, "SCCACHE_BASEDIRS").as_deref(), Some("/v/wt/a:/v/wt/b"));
        assert_eq!(
            last(&child, "SCCACHE_BASEDIRS_VERBATIM_ENV_DEPS").as_deref(),
            Some("CARGO_MANIFEST_DIR,CARGO_MANIFEST_PATH")
        );
    }

    fn git_in(dir: &Path, args: &[&str]) {
        let out = crate::worktree::git::git_at(dir).text(args).unwrap_or_else(|e| panic!("{e}"));
        drop(out);
    }

    fn repo_with(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        for a in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.email", "t@example.invalid"],
            &["config", "user.name", "t"],
            &["commit", "-q", "--allow-empty", "-m", "c"],
        ] {
            git_in(dir, a);
        }
    }

    /// The bases are this repository's worktrees and nothing else: the repo's main checkout, its added worktrees (anywhere on disk),
    /// and never a sibling folder that is another repository (2026-11-26: 77 unrelated bases, none of the agents' worktrees).
    #[test]
    fn the_bases_are_exactly_this_repositorys_worktrees_never_unrelated_sibling_repositories() {
        let t = tempfile::tempdir().unwrap();
        let root = paddock_env::winpath::real(t.path()).unwrap();
        let main = root.join("repos").join("main");
        let unrelated = root.join("repos").join("unrelated");
        repo_with(&main);
        repo_with(&unrelated);
        for w in ["wt-a", "wt-b"] {
            git_in(
                &main,
                &["worktree", "add", "-q", "-b", w, root.join("elsewhere").join(w).to_str().unwrap()],
            );
        }
        // Asked from inside a subfolder of a worktree, the same list, in sorted order (a stable stamp).
        let from = root.join("elsewhere").join("wt-b");
        let roots = worktree_roots(&from);
        let want = [
            root.join("elsewhere").join("wt-a"),
            root.join("elsewhere").join("wt-b"),
            main.clone(),
        ];
        // git prints `C:/...` on Windows: compared as paths, not as text (run 9129).
        assert_eq!(roots.len(), want.len(), "{roots:?}");
        for (got, want) in roots.iter().zip(&want) {
            assert!(paddock_testkit::path::same_path(got, want), "{got} is not {}", want.display());
        }
        assert!(!roots.iter().any(|r| r.contains("unrelated")), "{roots:?}");
        // Not a repository: no bases (never a guess from the folder's neighbours).
        let bare = root.join("plain");
        std::fs::create_dir_all(&bare).unwrap();
        assert_eq!(worktree_roots(&bare), Vec::<String>::new());
    }

    /// The list the server is restarted with is the repository `prepare` runs in, whatever its worktrees are called: a worktree named
    /// `old-...` made the restart test red on the dev machine, whose real list it read (run of 2026-12-09).
    #[cfg(unix)]
    #[test]
    fn the_start_records_the_repositorys_worktrees_even_when_one_is_named_old() {
        let (_h, e, bin) = fake(0, None);
        let run = run_folder(&e).unwrap();
        let t = tempfile::tempdir().unwrap();
        let root = paddock_env::winpath::real(t.path()).unwrap();
        let main = root.join("main");
        repo_with(&main);
        git_in(
            &main,
            &["worktree", "add", "-q", "-b", "old-shots", root.join("old-shots").to_str().unwrap()],
        );
        assert!(matches!(prepare_in(&e, Install::OnDemand, Some(&main), &|_| {}), Outcome::Ready(_)));
        assert_eq!(
            calls(&bin),
            ["--start-server"],
            "no server runs: started with the current list (a running one is never stopped here)"
        );
        let recorded = std::fs::read_to_string(stamp_file(&run)).unwrap();
        let line = recorded.lines().find(|l| l.starts_with("bases=")).unwrap();
        assert!(
            line.contains("old-shots") && line != "bases=/old",
            "the repository's own list is recorded: {recorded}"
        );
    }

    #[test]
    fn the_local_prefix_is_ci_s_for_the_same_os_and_arch() {
        assert_eq!(
            default_prefix(),
            ci_prefix(crate::ci_setup_rust::host_runner_os(), std::env::consts::ARCH)
        );
        assert!(default_prefix().starts_with("paddock-ci/"), "{}", default_prefix());
        let home = tempfile::tempdir().unwrap();
        let e = s3_env(home.path(), 1);
        let (b, _) = choose(&e, &|_| Ok(())).unwrap();
        let Backend::Tiered { s3, .. } = &b else { panic!("tiered") };
        assert_eq!(s3.prefix, default_prefix());
        let mut e2 = e.clone();
        e2.insert("PADDOCK_SCCACHE_BACKEND".into(), "s3".into());
        e2.insert("PADDOCK_SCCACHE_S3_BUCKET".into(), "b".into());
        e2.insert("PADDOCK_SCCACHE_S3_ENDPOINT".into(), "h:1".into());
        let Backend::S3(s) = backend(&e2).unwrap() else { panic!("s3") };
        assert_eq!(s.prefix, default_prefix(), "one definition for both ways to the same default");
    }

    #[test]
    fn a_server_is_restarted_only_when_it_is_ours_and_what_it_started_with_changed() {
        assert!(must_restart(true, Some("old"), "new"), "the list changed");
        assert!(must_restart(true, None, "new"), "an older server that never recorded it: once");
        assert!(!must_restart(true, Some("same"), "same"), "nothing changed");
        assert!(!must_restart(false, Some("old"), "new"), "a foreign server is never touched");
    }

    /// The stamp is the bases and the key prefix: the two things the server reads once and `--show-adv-stats` cannot confirm fully.
    #[test]
    fn the_start_stamp_names_the_bases_and_the_prefix() {
        let local = Backend::Local {
            dir: "/c".into(),
            size: "1G".into(),
        };
        let t = Backend::Tiered {
            dir: "/c-s3".into(),
            size: "1G".into(),
            s3: S3 {
                bucket: "b".into(),
                endpoint: "h:1".into(),
                region: "auto".into(),
                ssl: false,
                prefix: "p/x".into(),
            },
        };
        let b1 = basedir_vars(&["/w/a".into(), "/w/b".into()], false);
        let b2 = basedir_vars(&["/w/a".into(), "/w/b".into(), "/w/c".into()], false);
        assert_ne!(start_stamp(&local, &b1), start_stamp(&local, &b2));
        assert_ne!(start_stamp(&t, &b1), start_stamp(&t, &b1).replace("p/x", "p/y"));
        assert!(start_stamp(&t, &b1).contains("p/x") && start_stamp(&t, &b1).contains("/w/a:/w/b"));
        assert_eq!(start_stamp(&t, &b1), start_stamp(&t, &b1));
    }

    /// A server on our port, ours by its stats, that was started with another list of bases: `./dev sccache env` stops it through its
    /// own client (`--stop-server`, never a kill) and starts it again with the current list, once; the next call leaves it alone.
    #[cfg(unix)]
    #[test]
    fn a_server_started_with_other_bases_is_left_running_by_a_gate_and_a_check_and_warned_about() {
        let (h, mut e, bin) = fake(0, None);
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        e.insert("SCCACHE_SERVER_PORT".into(), listener.local_addr().unwrap().port().to_string());
        let run = run_folder(&e).unwrap();
        std::fs::create_dir_all(&run).unwrap();
        std::fs::write(stamp_file(&run), "bases=/old\nprefix=\n").unwrap();
        let main = h.path().join("main");
        repo_with(&main);
        for install in [Install::OnDemand, Install::Never] {
            let said = std::cell::RefCell::new(Vec::new());
            let out = prepare_in(&e, install, Some(&main), &|l| said.borrow_mut().push(l.to_string()));
            let said = said.into_inner();
            assert!(matches!(out, Outcome::Ready(_)), "{out:?}");
            assert_eq!(calls(&bin), Vec::<String>::new(), "no stop, no start: the server stays as it is");
            assert!(
                said.iter()
                    .any(|l| l.contains("other base folders") && l.contains("./dev sccache restart") && l.starts_with("::warning::")),
                "{said:?}"
            );
        }
        assert_eq!(
            std::fs::read_to_string(stamp_file(&run)).unwrap(),
            "bases=/old\nprefix=\n",
            "the stamp is not touched either"
        );
        drop(listener);
    }
    /// Cargo reads `.cargo/config.toml` of every folder above the one it runs in, so a file beside the worktrees puts the wrapper into every
    /// cargo of every worktree, in any shell (a bare `cargo` in an agent's fresh shell too), without a line in the repository (Windows
    /// cannot start an extensionless script as `build.rustc-wrapper`). The environment's `RUSTC_WRAPPER` still wins (cargo's own rule).
    #[test]
    fn the_wrapper_is_set_for_every_cargo_below_the_worktree_root_and_a_foreign_file_is_never_overwritten() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("wt");
        let shim = Path::new("/h/tools/sccache/0.20.1/shim/sccache");
        assert_eq!(ensure_machine_config(&root, shim, Move::Always).unwrap(), MachineConfig::Written);
        let file = root.join(".cargo").join("config.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        let parsed: toml::Table = text.parse().unwrap();
        assert_eq!(
            parsed["build"]["rustc-wrapper"].as_str(),
            Some("/h/tools/sccache/0.20.1/shim/sccache"),
            "{text}"
        );
        assert_eq!(
            ensure_machine_config(&root, shim, Move::Always).unwrap(),
            MachineConfig::Current,
            "the same file is left alone"
        );
        let moved = Path::new("/h2/shim/sccache");
        assert_eq!(
            ensure_machine_config(&root, moved, Move::Always).unwrap(),
            MachineConfig::Written,
            "ours is updated"
        );
        assert!(std::fs::read_to_string(&file).unwrap().contains("/h2/shim/sccache"));
        std::fs::write(&file, "[build]\njobs = 3\n").unwrap();
        assert_eq!(
            ensure_machine_config(&root, shim, Move::Always).unwrap(),
            MachineConfig::Foreign,
            "somebody's own config stays"
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "[build]\njobs = 3\n");
    }
    #[cfg(unix)]
    #[test]
    fn the_own_launcher_copy_is_made_once_replaced_when_the_tool_changes_and_never_written_in_place() {
        use std::os::unix::fs::MetadataExt;
        let d = tempfile::tempdir().unwrap();
        let bin = d.path().join("0.22.0").join("sccache");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        let exe = d.path().join("paddock-dev");
        std::fs::write(&exe, b"tool v1").unwrap();
        let (launch, made) = record_own_launch(&bin, &exe).unwrap();
        assert!(made && launch == launch_for(&bin));
        assert_eq!(std::fs::read(&launch).unwrap(), b"tool v1");
        let inode = std::fs::metadata(&launch).unwrap().ino();
        let (_, again) = record_own_launch(&bin, &exe).unwrap();
        assert!(!again, "the same tool: nothing is written");
        assert_eq!(std::fs::metadata(&launch).unwrap().ino(), inode);
        std::fs::write(&exe, b"tool version two").unwrap();
        let (_, replaced) = record_own_launch(&bin, &exe).unwrap();
        assert!(replaced, "another tool of the same pin replaces the copy");
        assert_eq!(std::fs::read(&launch).unwrap(), b"tool version two");
        assert_ne!(
            std::fs::metadata(&launch).unwrap().ino(),
            inode,
            "renamed over, not rewritten in place"
        );
        assert_eq!(
            std::fs::read_dir(launch.parent().unwrap()).unwrap().count(),
            1,
            "no temporary file is left"
        );
    }

    /// The files a machine's builds share, and how often a branch may change them: a wrapper and a launcher that work stay as they are, whoever
    /// prepares next. Only `restart` moves them.
    #[cfg(unix)]
    #[test]
    fn a_tool_of_another_branch_changes_nothing_that_the_others_use() {
        let (h, e, bin) = fake(0, None);
        // What the tool of main left: the shared configuration names its wrapper, which has a launcher.
        let root = h.path().join("worktrees");
        let theirs = bin.dir().join("0123456789ab").join(SHIM_DIR).join("sccache");
        let launch = bin.dir().join("0123456789ab").join("launch");
        for f in [&theirs, &launch] {
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "of main").unwrap();
        }
        assert_eq!(ensure_machine_config(&root, &theirs, Move::Always).unwrap(), MachineConfig::Written);
        let run = run_folder(&e).unwrap();
        std::fs::create_dir_all(&run).unwrap();
        std::fs::write(run.join("launcher"), launch.display().to_string()).unwrap();
        let shared = |f: &Path| std::fs::read_to_string(f).unwrap();
        let config = root.join(".cargo").join("config.toml");
        let before = (shared(&config), shared(&theirs), shared(&launch), shared(&run.join("launcher")));

        // This tool, a branch with another wrapper text, prepares.
        let mine = rustc_wrapper_for(bin.program());
        assert_ne!(mine, theirs);
        let Outcome::Ready(ready) = prepare(&e, Install::OnDemand) else {
            panic!("the fake server is ready")
        };
        assert_eq!(
            ensure_machine_config(&root, &mine, Move::WhenBroken).unwrap(),
            MachineConfig::Other(theirs.clone())
        );
        // A gate and a typed step prepare too.
        for install in [Install::Never, Install::ServerOnly] {
            assert!(matches!(prepare(&e, install), Outcome::Ready(_)), "{install:?}");
        }
        let after = (shared(&config), shared(&theirs), shared(&launch), shared(&run.join("launcher")));
        assert_eq!(before, after);
        // Its own builds use its own wrapper, which has a launcher of its own.
        assert!(ready.vars.contains(&("RUSTC_WRAPPER".into(), mine.display().to_string())));
        assert!(paddock_testkit::path::is_file(&mine));
        // The launcher too: a branch makes one for its own wrapper, and one that is there stays, whichever tool of that wrapper comes next.
        let (first, second) = (h.path().join("first"), h.path().join("second-tool"));
        std::fs::write(&first, "first").unwrap();
        std::fs::write(&second, "second tool").unwrap();
        for exe in [&first, &second] {
            keep_a_launcher(bin.program(), &run, Some(exe), None);
            assert_eq!(shared(&launch_for(bin.program())), "first");
        }
        assert_eq!((shared(&launch), shared(&run.join("launcher"))), (before.2, before.3));

        // Positive control: a wrapper that is gone is replaced, or no cargo below the root would build.
        std::fs::remove_file(&theirs).unwrap();
        assert_eq!(
            ensure_machine_config(&root, &mine, Move::WhenBroken).unwrap(),
            MachineConfig::Written
        );
        assert!(shared(&config).contains(&mine.display().to_string()));
        std::fs::remove_file(&launch).unwrap();
        keep_a_launcher(bin.program(), &run, Some(&second), None);
        assert_eq!(shared(&run.join("launcher")), launch_for(bin.program()).display().to_string());

        // What cannot be looked at is not proven gone: nothing takes its place.
        for it in [launch_for(bin.program()), run.join("launcher")] {
            std::fs::remove_file(&it).unwrap();
            std::os::unix::fs::symlink(&it, &it).unwrap();
            keep_a_launcher(bin.program(), &run, Some(&second), None);
            assert_eq!(std::fs::read_link(&it).unwrap(), it);
        }
    }

    /// Each text of the wrapper has a place of its own, so two tools never write the same file with different words.
    #[test]
    fn the_wrappers_place_follows_from_its_text() {
        let bin = Path::new("tools/sccache/0.22.0/sccache");
        let place = shim_at(bin, "one");
        assert_eq!(place, shim_at(bin, "one"));
        assert_ne!(place, shim_at(bin, "two"));
        assert!(
            place.starts_with("tools/sccache/0.22.0") && place.ends_with("shim/sccache"),
            "{}",
            place.display()
        );
    }

    /// The launcher the shim runs to start our server when it is down must outlive the run that recorded it. A run's own binary is a
    /// held hard link that is removed when the run ends (2026-11-26: the recorded launcher was always stale, so a down server meant plain
    /// rustc for good), so the launcher is the primary checkout's `./dev` script: it stays while the repository does, from any worktree.
    #[test]
    fn the_recorded_launcher_is_the_primary_checkouts_dev_script_and_outlives_the_recording_run() {
        let t = tempfile::tempdir().unwrap();
        let root = paddock_env::winpath::real(t.path()).unwrap();
        let main = root.join("main");
        repo_with(&main);
        git_in(
            &main,
            &["worktree", "add", "-q", "-b", "w1", root.join("wt").join("w1").to_str().unwrap()],
        );
        let w1 = root.join("wt").join("w1");
        assert_eq!(
            launcher_for(&w1),
            None,
            "no ./dev script in the repository: nothing is recorded (never a path that is not there)"
        );
        std::fs::write(main.join("dev"), "#!/bin/sh\n").unwrap();
        assert_eq!(
            launcher_for(&w1),
            Some(main.join("dev")),
            "from a worktree, the primary checkout's script"
        );
        std::fs::create_dir_all(main.join("crates")).unwrap();
        assert_eq!(
            launcher_for(&main.join("crates")),
            Some(main.join("dev")),
            "from a folder inside the primary checkout"
        );
        // The recording run: writes the file; nothing it holds is the launcher, so it exists after the run's own files are gone.
        let run = root.join("run");
        std::fs::create_dir_all(&run).unwrap();
        assert!(record_launcher(&run, &w1));
        let recorded = PathBuf::from(std::fs::read_to_string(run.join("launcher")).unwrap());
        assert_eq!(recorded, main.join("dev"));
        assert!(
            paddock_testkit::path::is_file(&recorded),
            "still there after the recording run exits"
        );
        assert!(
            !record_launcher(&run, &root.join("plain")),
            "not a repository: nothing recorded, the old file is left"
        );
        assert_eq!(
            std::fs::read_to_string(run.join("launcher")).unwrap(),
            main.join("dev").display().to_string()
        );
    }

    // ---- user decision 634: our own server puts itself right ----

    /// A server that runs on the port of a test: held by the test, so `listening` sees it and nothing else can take the port.
    #[cfg(unix)]
    struct Running {
        _held: std::net::TcpListener,
        env: HashMap<String, String>,
        bin: paddock_testkit::Installed,
        _home: tempfile::TempDir,
    }

    /// A fake sccache answering for a server that runs on another disk folder than the one this call wants. Before `--stop-server` its
    /// stats say `/other` and count `before` compile requests (`after_first_look` on the second look: a busy server); after it, the wanted
    /// folder.
    #[cfg(unix)]
    fn running_on_another_folder(busy: bool) -> Running {
        use paddock_testkit::{Actions, Case, StandIn};
        let home = tempfile::tempdir().unwrap();
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        // Its own port, folders and no credentials, together (lessons.md, 2026-12-20).
        let mut e = super::private_run::private_env(home.path(), held.local_addr().unwrap().port()).unwrap();
        e.insert("PATH".into(), "/usr/bin:/bin".into());
        let plain = home.path().join("cache").display().to_string();
        let bin = install_path(&e).unwrap();
        let dir = bin.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&dir).unwrap();
        let (stopped, looked) = (dir.join("stopped"), dir.join("looked"));
        let stats = |folder: &str, requests: u32| {
            Actions::new().stdout_with(&format!(
                "Compile requests                      {requests}\nEffective cache mode            ReadWrite\nCache location                  Local disk: \"{folder}\""
            ))
        };
        let mut fake = StandIn::new(&dir, "sccache")
            .records_args()
            .stdout("sccache 0.22.0")
            .when_args(&["--start-server"], Actions::new())
            .when_args(&["--stop-server"], Actions::new().writes(&stopped, ""))
            .when(
                &Case::new().args_start_with(&["--show-adv-stats"]).file_exists(&stopped),
                stats(&plain, 0),
            );
        if busy {
            // The first look finds 5 requests, every later one 9: something is compiling through it.
            fake = fake
                .when(
                    &Case::new()
                        .args_start_with(&["--show-adv-stats"])
                        .file_missing(&stopped)
                        .file_exists(&looked),
                    stats("/other", 9),
                )
                .when(
                    &Case::new()
                        .args_start_with(&["--show-adv-stats"])
                        .file_missing(&stopped)
                        .file_missing(&looked),
                    stats("/other", 5).writes(&looked, ""),
                );
        } else {
            fake = fake.when(
                &Case::new().args_start_with(&["--show-adv-stats"]).file_missing(&stopped),
                stats("/other", 5),
            );
        }
        let installed = fake.install().unwrap();
        write_shim(installed.program()).unwrap();
        Running {
            _held: held,
            env: e,
            bin: installed,
            _home: home,
        }
    }

    /// A server of an older release (`<tools>/0.19.0/sccache`) is listening, and this tool's pinned client cannot read its statistics
    /// (exit 2, "Mismatch of client/server versions?": what 0.22.0 does against 0.20.1). The older program answers for itself;
    /// `older_reads` false makes it fail too.
    #[cfg(unix)]
    fn older_server_the_pin_cannot_ask(older_reads: bool) -> (Running, paddock_testkit::Installed, String) {
        use paddock_testkit::{Actions, Case, StandIn};
        let r = running_on_another_folder(false);
        let pinned_dir = r.bin.dir().to_path_buf();
        let old_dir = pinned_dir.parent().unwrap().join("0.19.0");
        std::fs::create_dir_all(&old_dir).unwrap();
        let stopped = old_dir.join("stopped");
        let plain = r.env["SCCACHE_DIR"].clone();
        let stats = |folder: &str| {
            Actions::new().stdout_with(&format!(
                "Compile requests                      5\nEffective cache mode            ReadWrite\nCache location                  Local disk: \"{folder}\""
            ))
        };
        let mut older = StandIn::new(&old_dir, "sccache")
            .records_args()
            .stdout("sccache 0.19.0")
            .when_args(&["--stop-server"], Actions::new().writes(&stopped, ""));
        older = if older_reads {
            older.when(&Case::new().args_start_with(&["--show-adv-stats"]), stats("/other"))
        } else {
            older.when(
                &Case::new().args_start_with(&["--show-adv-stats"]),
                Actions::new().stderr("broken").exit(2),
            )
        };
        let older = older.install().unwrap();
        let pinned = StandIn::new(&pinned_dir, "sccache")
            .records_args()
            .stdout("sccache 0.22.0")
            .when_args(&["--start-server"], Actions::new())
            .when_args(&["--stop-server"], Actions::new())
            .when(
                &Case::new().args_start_with(&["--show-adv-stats"]).file_missing(&stopped),
                Actions::new().stderr("Mismatch of client/server versions?").exit(2),
            )
            .when(
                &Case::new().args_start_with(&["--show-adv-stats"]).file_exists(&stopped),
                stats(&plain),
            )
            .install()
            .unwrap();
        write_shim(pinned.program()).unwrap();
        let program = older.program().display().to_string();
        let r = Running { bin: pinned, ..r };
        (r, older, program)
    }

    #[cfg(unix)]
    #[test]
    fn the_restart_asks_and_stops_a_server_of_another_release_with_its_own_program() {
        let (r, older, program) = older_server_the_pin_cannot_ask(true);
        // After the older program stopped itself, the port is the pinned release's (the fake listener stays bound).
        let stopped = older.dir().join("stopped");
        let pinned = r.bin.program().display().to_string();
        let who = move |_: u16| {
            Some(if stopped.try_exists().unwrap() {
                pinned.clone()
            } else {
                program.clone()
            })
        };
        let kids = |_: u16| false;
        let say = |_: &str| {};
        let id = taken_over_after(older.dir().join("stopped"));
        let look = Look {
            listener_id: &id,
            ..test_look(&who, &kids, &say)
        };
        let done = restart_with(&r.env, paddock_testkit::wait::HANG_GUARD, &look);
        assert!(done.is_ok(), "{done:?}");
        assert!(
            calls(&older).iter().any(|c| c == "--stop-server"),
            "the running program stops itself: {:?}",
            calls(&older)
        );
        assert!(
            !calls(&r.bin).iter().any(|c| c == "--stop-server"),
            "the pin never stops it: {:?}",
            calls(&r.bin)
        );
    }

    /// Compiles that arrive while the server is down must find THIS release's launcher: before the old server is stopped the launcher copy,
    /// the file `launcher` and the shared configuration already name the pinned release (the old launcher ran in 6 of 6 rounds on a
    /// private port, and the configuration ended on the old shim every time).
    #[cfg(unix)]
    #[test]
    fn the_restart_puts_launcher_and_configuration_on_this_release_before_it_stops_the_old_server() {
        let (r, older, program) = older_server_the_pin_cannot_ask(true);
        let home = tempfile::tempdir().unwrap();
        let exe = home.path().join("paddock-dev");
        std::fs::write(&exe, b"this tool").unwrap();
        let root = home.path().join("root");
        let config = root.join(".cargo").join("config.toml");
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        let old_shim = "/old/tools/sccache/0.20.1/shim/sccache";
        std::fs::write(&config, format!("{MACHINE_CONFIG_MARK}\n[build]\nrustc-wrapper = {old_shim:?}\n")).unwrap();
        let run = run_folder(&r.env).unwrap();
        std::fs::create_dir_all(&run).unwrap();
        std::fs::write(run.join("launcher"), "/old/main/dev").unwrap();
        let launch = launch_for(r.bin.program());
        let stopped = older.dir().join("stopped");
        let pinned = r.bin.program().display().to_string();
        let who = move |_: u16| {
            Some(if stopped.try_exists().unwrap() {
                pinned.clone()
            } else {
                program.clone()
            })
        };
        let (seen_launch, seen_config) = (std::cell::Cell::new(false), std::cell::Cell::new(false));
        let (run2, launch2, config2) = (run.clone(), launch.clone(), config.clone());
        // Called while the old server still runs (before its stop): what a compile arriving now would find.
        let kids = |_: u16| {
            seen_launch.set(
                paddock_testkit::path::is_file(&launch2)
                    && std::fs::read_to_string(run2.join("launcher")).is_ok_and(|t| Path::new(t.trim()) == launch2),
            );
            seen_config.set(std::fs::read_to_string(&config2).is_ok_and(|t| t.contains("0.22.0") && !t.contains(old_shim)));
            false
        };
        let say = |_: &str| {};
        let id = taken_over_after(older.dir().join("stopped"));
        let look = Look {
            listener_id: &id,
            ..test_look(&who, &kids, &say)
        };
        let setup = Setup {
            exe: Some(exe),
            root: Some(root),
            moves: Move::Always,
        };
        let done = restart_with_setup(&r.env, paddock_testkit::wait::HANG_GUARD, &look, &setup);
        assert!(done.is_ok(), "{done:?}");
        assert!(seen_launch.get(), "the launcher was this release's before the stop");
        assert!(
            seen_config.get(),
            "the shared configuration named this release's shim before the stop"
        );
        assert!(
            calls(&older).iter().any(|c| c == "--stop-server"),
            "positive control: the old server was stopped"
        );
    }

    /// `after_start` with the program on the port given by `program`, the pid of the listener by `pid`, the given `stopped` and setup.
    #[cfg(unix)]
    fn after_start_with(
        program: Option<String>,
        pid: Option<paddock_proc::ProcessId>,
        stopped: Option<&Stopped>,
        setup: &Setup,
        launch: Option<&Path>,
    ) -> (Result<Vec<String>, String>, tempfile::TempDir, PathBuf) {
        let home = tempfile::tempdir().unwrap();
        let env = super::private_run::private_env(home.path(), 47_010).unwrap();
        let bin = install_path(&env).unwrap();
        let run = run_folder(&env).unwrap();
        std::fs::create_dir_all(&run).unwrap();
        // "PINNED" stands for this tool's own program in this home.
        let program = program.map(|p| if p == "PINNED" { bin.display().to_string() } else { p });
        let who = move |_: u16| program.clone();
        let kids = |_: u16| false;
        let say = |_: &str| {};
        let id = move |_: u16| pid;
        let look = Look {
            listening: &listening,
            program_of: &who,
            has_children: &kids,
            say: &say,
            idle_window: Duration::ZERO,
            listener_id: &id,
            limits: probe::Limits::real(),
        };
        let out = after_start(&env, &run, &bin, launch, setup, &look, stopped);
        (out, home, bin)
    }

    #[cfg(unix)]
    #[test]
    fn after_the_start_an_unknown_program_on_the_port_is_an_error_and_so_is_another_release() {
        let none = Setup::nothing();
        let (out, _h, _) = after_start_with(Some("/usr/local/bin/other".into()), None, None, &none, None);
        assert!(out.unwrap_err().contains("cannot be told or is not this tool's"));
        let (out, _h, _) = after_start_with(None, None, None, &none, None);
        assert!(out.unwrap_err().contains("cannot be told"), "no program at all is not proof either");
        // The pinned program itself is a success (positive control for the two errors above).
        let (out, _h, _) = after_start_with(Some("PINNED".into()), None, None, &none, None);
        assert_eq!(out, Ok(vec![]));
    }

    /// A stop that did not end the old server is not "a tool of another checkout started it": the pid before and after is compared.
    #[cfg(unix)]
    #[test]
    fn a_failed_stop_is_named_as_such_and_not_blamed_on_another_checkout() {
        let me = paddock_proc::ProcessId::of(std::process::id()).unwrap();
        let other = paddock_proc::ProcessId::of(1).unwrap();
        let stopped = Stopped {
            before: Some(me),
            note: "its --stop-server failed (exit 1): boom".into(),
        };
        let err_with = |listener_now: paddock_proc::ProcessId| {
            let home = tempfile::tempdir().unwrap();
            let env = super::private_run::private_env(home.path(), 47_011).unwrap();
            let bin = install_path(&env).unwrap();
            let old = bin.parent().unwrap().parent().unwrap().join("0.19.0").join("sccache");
            std::fs::create_dir_all(old.parent().unwrap()).unwrap();
            std::fs::write(&old, b"x").unwrap();
            let run = run_folder(&env).unwrap();
            std::fs::create_dir_all(&run).unwrap();
            let program = old.display().to_string();
            let who = move |_: u16| Some(program.clone());
            let (kids, say) = (|_: u16| false, |_: &str| {});
            let id = move |_: u16| Some(listener_now);
            let look = Look {
                listening: &listening,
                program_of: &who,
                has_children: &kids,
                say: &say,
                idle_window: Duration::ZERO,
                listener_id: &id,
                limits: probe::Limits::real(),
            };
            after_start(&env, &run, &bin, None, &Setup::nothing(), &look, Some(&stopped)).unwrap_err()
        };
        // The same listener as before the stop: the stop did not end it.
        let same = err_with(me);
        assert!(
            same.contains("did not end") && same.contains("boom") && !same.contains("another checkout"),
            "{same}"
        );
        let changed = err_with(other);
        assert!(
            changed.contains("another checkout started it first") && changed.contains("boom"),
            "{changed}"
        );
    }

    /// Which restart may move what every worktree uses, and that an answer git does not give moves nothing and is said.
    #[test]
    fn only_a_restart_in_the_main_checkout_moves_what_works_and_an_unknown_one_moves_nothing() {
        let (exe, root) = (PathBuf::from("tool"), Some(PathBuf::from("wt")));
        let not_known = || Err("no git".to_string());
        for (primary, own, folder, moves, said) in [
            (Ok(true), Ok(exe.clone()), Ok(root.clone()), Move::Always, 0),
            (Ok(false), Ok(exe.clone()), Ok(root.clone()), Move::WhenBroken, 0),
            (Err("no git".to_string()), Ok(exe.clone()), Ok(root.clone()), Move::WhenBroken, 1),
            (Ok(true), not_known().map(|()| exe.clone()), Ok(root.clone()), Move::WhenBroken, 1),
            (Ok(true), Ok(exe.clone()), not_known().map(|()| root.clone()), Move::WhenBroken, 1),
        ] {
            let lines = std::cell::RefCell::new(Vec::new());
            let setup = setup_of(primary, own, folder, &|l| lines.borrow_mut().push(l.to_string()));
            assert_eq!(setup.moves, moves);
            let want = if said == 0 {
                (Some(exe.clone()), root.clone())
            } else {
                (None, None)
            };
            assert_eq!((setup.exe, setup.root), want);
            let lines = lines.into_inner();
            assert_eq!(lines.len(), said, "{lines:?}");
            assert!(
                lines.iter().all(
                    |l| l.contains("no git") && l.contains("put that right and run `./dev sccache restart` again in the main checkout")
                )
            );
        }
    }

    /// Where the file `launcher` cannot be read, every shim may use this copy: a branch leaves it, and only the restart itself says so.
    #[cfg(unix)]
    #[test]
    fn a_launcher_file_that_cannot_be_read_leaves_the_copy_and_is_named_after_the_start() {
        let home = tempfile::tempdir().unwrap();
        let env = super::private_run::private_env(home.path(), 47_010).unwrap();
        let (bin, run) = (install_path(&env).unwrap(), run_folder(&env).unwrap());
        std::fs::create_dir_all(run.join("launcher")).unwrap();
        let (exe, launch) = (home.path().join("tool"), launch_for(&bin));
        std::fs::write(&exe, "repaired").unwrap();
        write_shim(&bin).unwrap();
        std::fs::write(&launch, "of the others").unwrap();
        let setup = Setup {
            exe: Some(exe),
            root: None,
            moves: Move::WhenBroken,
        };
        assert_eq!(put_launch_right(&bin, &run, &setup).unwrap(), None);
        assert_eq!(std::fs::read_to_string(&launch).unwrap(), "of the others");
        let (who, kids, say, id) = (look_as(bin.display().to_string()), |_: u16| false, |_: &str| {}, |_: u16| None);
        let look = Look {
            listener_id: &id,
            ..test_look(&who, &kids, &say)
        };
        let err = after_start(&env, &run, &bin, Some(&launch), &setup, &look, None).unwrap_err();
        assert!(err.contains("not known: ") && err.contains("could not be put right"), "{err}");
    }

    /// Outside every repository there is nothing to say; a repository that git cannot read gives no base folders and no launcher either.
    #[test]
    fn a_repository_that_git_cannot_read_gives_no_base_folders_and_no_launcher() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".git"), "gitdir: nowhere\n").unwrap();
        assert_eq!(worktree_roots(dir.path()), Vec::<String>::new());
        assert_eq!(launcher_for(dir.path()), None);
    }

    /// Nobody restarts a healthy server for something that could not be read: neither git's list of worktrees nor the record of its start.
    #[cfg(unix)]
    #[test]
    fn a_server_is_not_called_unfit_for_what_could_not_be_read() {
        let (h, mut e, bin) = fake(0, None);
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        e.insert("SCCACHE_SERVER_PORT".into(), listener.local_addr().unwrap().port().to_string());
        let run = run_folder(&e).unwrap();
        std::fs::create_dir_all(&run).unwrap();
        let broken = h.path().join("broken");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join(".git"), "gitdir: nowhere\n").unwrap();
        let said = |from: &Path| {
            let lines = std::cell::RefCell::new(Vec::new());
            let out = prepare_in(&e, Install::Never, Some(from), &|l| lines.borrow_mut().push(l.to_string()));
            assert!(matches!(out, Outcome::Ready(_)), "{out:?}");
            lines.into_inner()
        };
        let advice = |lines: &[String]| lines.iter().any(|l| l.contains("sccache restart"));
        std::fs::write(stamp_file(&run), "bases=/v/wt/a\nprefix=\n").unwrap();
        let lines = said(&broken);
        assert!(!advice(&lines), "{lines:?}");
        // What was read and does not fit is still said, from there too.
        std::fs::write(stamp_file(&run), "bases=/v/wt/a\nprefix=another\n").unwrap();
        assert!(advice(&said(&broken)));
        std::fs::remove_file(stamp_file(&run)).unwrap();
        assert!(advice(&said(&broken)), "an older server wrote no record");
        std::fs::create_dir(stamp_file(&run)).unwrap();
        let lines = said(Path::new(env!("CARGO_MANIFEST_DIR")));
        assert!(!advice(&lines), "{lines:?}");
        assert_eq!(calls(&bin), Vec::<String>::new());
    }

    #[test]
    fn a_worktree_root_that_is_not_known_is_not_called_unset() {
        let (unset, unknown) = (no_machine_config(None), no_machine_config(Some("the repository is not known (x)")));
        assert!(unset.contains("no worktree root is set") && unset.contains("eval"), "{unset}");
        assert!(
            unknown.contains("the repository is not known (x)") && unknown.contains("put that right"),
            "{unknown}"
        );
        assert!(!unknown.contains("no worktree root is set"), "{unknown}");
    }

    /// A branch replaces the starter of its own wrapper, so that a repaired one arrives, and never the one that every worktree uses.
    #[cfg(unix)]
    #[test]
    fn a_restart_in_a_branch_replaces_its_own_starter_and_not_the_shared_one() {
        let home = tempfile::tempdir().unwrap();
        let env = super::private_run::private_env(home.path(), 47_010).unwrap();
        let (bin, run) = (install_path(&env).unwrap(), run_folder(&env).unwrap());
        std::fs::create_dir_all(&run).unwrap();
        let (exe, others, launch) = (home.path().join("tool"), home.path().join("others"), launch_for(&bin));
        std::fs::write(&exe, "repaired").unwrap();
        std::fs::write(&others, "of the others").unwrap();
        let setup = Setup {
            exe: Some(exe),
            root: None,
            moves: Move::WhenBroken,
        };
        for (named, after) in [(&others, "repaired"), (&launch, "broken")] {
            write_shim(&bin).unwrap();
            std::fs::write(&launch, "broken").unwrap();
            std::fs::write(run.join("launcher"), named.display().to_string()).unwrap();
            assert_eq!(put_launch_right(&bin, &run, &setup).unwrap(), None);
            assert_eq!(std::fs::read_to_string(&launch).unwrap(), after);
            assert_eq!(std::fs::read_to_string(run.join("launcher")).unwrap(), named.display().to_string());
        }
    }

    /// The launcher file and the shared configuration are read again after the start and put right when something wrote them in the gap;
    /// a configuration that is not this tool's, and a missing worktree root, are named in the result.
    #[cfg(unix)]
    #[test]
    fn after_the_start_launcher_and_configuration_are_put_right_and_the_odd_cases_are_named() {
        let home = tempfile::tempdir().unwrap();
        let env = super::private_run::private_env(home.path(), 47_010).unwrap();
        let bin = install_path(&env).unwrap();
        let run = run_folder(&env).unwrap();
        std::fs::create_dir_all(&run).unwrap();
        let launch = launch_for(&bin);
        let root = home.path().join("root");
        let config = root.join(".cargo").join("config.toml");
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        let old_shim = "old-shim-path";
        std::fs::write(&config, format!("{MACHINE_CONFIG_MARK}\n[build]\nrustc-wrapper = {old_shim:?}\n")).unwrap();
        std::fs::write(run.join("launcher"), "old-launcher").unwrap();
        let setup = Setup {
            exe: Some(home.path().join("tool")),
            root: Some(root.clone()),
            moves: Move::Always,
        };
        let who = {
            let p = bin.display().to_string();
            move |_: u16| Some(p.clone())
        };
        let (kids, say, id) = (|_: u16| false, |_: &str| {}, |_: u16| None);
        let look = Look {
            listening: &listening,
            program_of: &who,
            has_children: &kids,
            say: &say,
            idle_window: Duration::ZERO,
            listener_id: &id,
            limits: probe::Limits::real(),
        };
        let notes = after_start(&env, &run, &bin, Some(&launch), &setup, &look, None).unwrap();
        assert_eq!(
            std::fs::read_to_string(run.join("launcher")).unwrap().trim(),
            launch.display().to_string()
        );
        let text = std::fs::read_to_string(&config).unwrap();
        assert!(
            text.contains(&rustc_wrapper_for(&bin).display().to_string()) && !text.contains(old_shim),
            "{text}"
        );
        assert!(
            notes.iter().any(|n| n.contains("launcher file named")) && notes.iter().any(|n| n.contains("named another shim")),
            "{notes:?}"
        );
        // Not this tool's file: left alone and named.
        std::fs::write(&config, "[build]\njobs = 2\n").unwrap();
        let notes = after_start(&env, &run, &bin, Some(&launch), &setup, &look, None).unwrap();
        assert_eq!(std::fs::read_to_string(&config).unwrap(), "[build]\njobs = 2\n");
        assert!(notes.iter().any(|n| n.contains("not this tool's")), "{notes:?}");
        // No worktree root: said.
        let no_root = Setup {
            exe: setup.exe.clone(),
            root: None,
            moves: Move::Always,
        };
        let notes = after_start(&env, &run, &bin, Some(&launch), &no_root, &look, None).unwrap();
        assert!(notes.iter().any(|n| n.contains("no worktree root")), "{notes:?}");
    }

    /// An old checkout's tool that takes the port first (its launcher ran in the gap) is a failure with the next step, never a success.
    #[cfg(unix)]
    #[test]
    fn the_restart_fails_with_a_next_step_when_a_server_of_another_release_holds_the_port_after_the_start() {
        let (r, older, program) = older_server_the_pin_cannot_ask(true);
        // The port stays with the older release after the stop: its launcher won the race.
        let who = look_as(program);
        let kids = |_: u16| false;
        let say = |_: &str| {};
        let id = taken_over_after(older.dir().join("stopped"));
        let look = Look {
            listener_id: &id,
            ..test_look(&who, &kids, &say)
        };
        let err = restart_with(&r.env, paddock_testkit::wait::HANG_GUARD, &look).unwrap_err();
        assert!(
            err.contains("runs release 0.19.0") && err.contains("--stop-server") && err.contains("restart"),
            "{err}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_server_of_another_release_keeps_the_cache_on_and_gets_the_version_warning() {
        let (r, _older, program) = older_server_the_pin_cannot_ask(true);
        let who = look_as(program);
        let said = std::cell::RefCell::new(Vec::new());
        let say = |l: &str| said.borrow_mut().push(l.to_string());
        let kids = |_: u16| false;
        let out = prepare_look(&r.env, Install::Never, None, &test_look(&who, &kids, &say));
        assert!(matches!(out, Outcome::Ready(_)), "the cache stays on: {out:?}");
        assert!(
            said.borrow().iter().any(|l| l.contains("runs release 0.19.0")),
            "{:?}",
            said.borrow()
        );
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_statistics_are_their_own_answer_and_never_busy() {
        let (r, older, program) = older_server_the_pin_cannot_ask(false);
        let who = look_as(program);
        let kids = |_: u16| false;
        let say = |_: &str| {};
        let look = test_look(&who, &kids, &say);
        let err = restart_with(&r.env, paddock_testkit::wait::HANG_GUARD, &look).unwrap_err();
        assert!(err.contains("cannot be read") && !err.contains("busy"), "{err}");
        assert!(!calls(&older).iter().any(|c| c == "--stop-server"), "not stopped on a guess");
    }

    /// What `ps` shows for the listener: the real form of our server is its binary with no arguments.
    #[cfg(unix)]
    fn look_as(program: String) -> impl Fn(u16) -> Option<String> {
        move |_| Some(program.clone())
    }

    #[cfg(unix)]
    fn go(r: &Running, install: Install, program: &str) -> Outcome {
        go_with(r, install, &look_as(program.to_string()), false)
    }

    /// [`go`] with the program lookup given and whether the listener has child processes (a compile running through it).
    #[cfg(unix)]
    fn go_with(r: &Running, install: Install, who: &dyn Fn(u16) -> Option<String>, children: bool) -> Outcome {
        let kids = move |_: u16| children;
        let say = |_: &str| {};
        let look = Look {
            listening: &listening,
            program_of: who,
            has_children: &kids,
            say: &say,
            idle_window: Duration::ZERO,
            listener_id: &probe::listener_id,
            limits: probe::Limits::real(),
        };
        prepare_look(&r.env, install, None, &look)
    }

    #[cfg(unix)]
    #[test]
    fn a_server_of_ours_with_other_settings_is_left_running_and_warned_about_by_every_path_that_is_not_the_restart() {
        for busy in [false, true] {
            for install in [Install::OnDemand, Install::Never] {
                let r = running_on_another_folder(busy);
                let bin = r.bin.program().display().to_string();
                let said = std::cell::RefCell::new(Vec::new());
                let say = |l: &str| said.borrow_mut().push(l.to_string());
                let who = look_as(bin.clone());
                let kids = |_: u16| busy;
                let out = prepare_look(&r.env, install, None, &test_look(&who, &kids, &say));
                assert!(matches!(out, Outcome::Ready(_)), "builds go on: {out:?}");
                assert_eq!(calls(&r.bin), Vec::<String>::new(), "never stopped (busy {busy}, {install:?})");
                assert!(
                    said.borrow()
                        .iter()
                        .any(|l| l.contains("does not match") && l.contains("./dev sccache restart")),
                    "{:?}",
                    said.borrow()
                );
            }
        }
    }

    /// One list of client variables (`CLIENT_ENV`, with the key variables): the shim exports each of them before it runs sccache and
    /// `./dev sccache env` hands each to a build, so the shim path and the eval path cannot drift apart again (errno 49 of 2026-12-20: only
    /// the eval path had SCCACHE_IGNORE_SERVER_IO_ERROR).
    #[test]
    fn the_shim_and_the_ready_variables_carry_every_client_variable_of_the_shared_list() {
        let bin = Path::new("tools-home/sccache/0.22.0/sccache");
        let shim = shim_text(bin);
        let vars = ready_vars(
            bin,
            &Backend::Local {
                dir: "d".into(),
                size: "1G".into(),
            },
            &[],
        );
        assert!(!CLIENT_ENV.is_empty(), "the list is not empty: the test looks at something");
        for (k, v) in CLIENT_ENV {
            assert!(shim.contains(&format!("export {k}={v}; ")), "the shim does not export {k}");
            assert!(vars.iter().any(|(n, x)| n == k && x == v), "ready_vars does not hand {k} to builds");
        }
        for (k, v) in CI_KEY_ENV {
            assert!(shim.contains(&format!("export {k}={v}; ")), "the shim does not export {k}");
        }
        // Exported before each `exec` of a compile, rustc's and a C compiler's.
        let compiles = &shim[shim.find("[ \"$vars\" = rustc ]").unwrap()..];
        let execs: Vec<&str> = compiles
            .split_inclusive("exec 'tools-home")
            .filter(|t| t.contains("exec "))
            .collect();
        assert_eq!(execs.len(), 2, "{compiles}");
        assert!(
            execs.iter().all(|t| t.contains("export SCCACHE_IGNORE_SERVER_IO_ERROR")),
            "{compiles}"
        );
    }

    /// The pair (release, setup format) changes together: a release pin of 0.22.0 or later carries format 3 or later.
    #[test]
    fn the_release_pin_and_the_setup_format_are_one_pair() {
        assert_eq!(
            (SCCACHE_VERSION, STAMP_FORMAT),
            ("0.22.0", 3),
            "change both together (and say why in STAMP_FORMAT's comment)"
        );
        assert!(release_older("0.20.1", "0.22.0") && !release_older("0.22.0", "0.22.0") && !release_older("0.23.0", "0.22.0"));
        let env = env(&[]);
        assert!(version_notice(&env, "0.20.1").contains("older worktree"));
        let newer = version_notice(&env, "0.23.0");
        assert!(newer.contains("behind main") && !newer.contains("older worktree"), "{newer}");
    }

    /// The setup format is 3 from sccache 0.22.0 on: an older tool with the format check then refuses to put the previous release back.
    #[test]
    fn the_setup_format_is_3_so_older_tools_with_the_check_refuse_to_replace_this_tools_server() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(format_file(dir.path()), "3\n").unwrap();
        assert!(!newer_setup(dir.path()).unwrap(), "this tool's own format is not newer");
        std::fs::write(format_file(dir.path()), format!("{}\n", STAMP_FORMAT + 1)).unwrap();
        assert!(newer_setup(dir.path()).unwrap());
        for (what, why) in [("", "holds no number"), ("new", "holds no number")] {
            std::fs::write(format_file(dir.path()), what).unwrap();
            let said = newer_setup(dir.path()).unwrap_err();
            assert!(said.contains(why) && said.contains("start-format"), "{said}");
        }
        assert_eq!(newer_setup(&dir.path().join("none")), Ok(false), "no file: an older tool's");
        std::fs::remove_file(format_file(dir.path())).unwrap();
        std::fs::create_dir(format_file(dir.path())).unwrap();
        let said = newer_setup(dir.path()).unwrap_err();
        assert!(said.contains("cannot be read"), "{said}");
    }

    /// The explicit restart waits for an in-flight compile: it stops the server only after the listener had no child for a look, and says
    /// so and leaves it running when the compile outlasts `--max`.
    #[cfg(unix)]
    #[test]
    fn the_explicit_restart_waits_for_an_in_flight_compile_then_stops_once() {
        let r = running_on_another_folder(false);
        let bin = r.bin.program().display().to_string();
        let asked = std::cell::Cell::new(0u32);
        let kids = |_: u16| {
            asked.set(asked.get() + 1);
            asked.get() <= 3
        };
        let who = look_as(bin);
        let say = |_: &str| {};
        let id = taken_over_after(r.bin.dir().join("stopped"));
        let look = Look {
            listener_id: &id,
            ..test_look(&who, &kids, &say)
        };
        let done = restart_with(&r.env, paddock_testkit::wait::HANG_GUARD, &look);
        assert!(done.is_ok(), "{done:?}");
        assert!(asked.get() >= 4, "it looked again and again while a compile ran: {}", asked.get());
        assert_eq!(calls(&r.bin), ["--stop-server"], "one stop, after the compile ended");
    }

    /// Whether a server is there can't be told: nothing is started, stopped or asked, the reason is said, and a bypass stays.
    #[cfg(unix)]
    #[test]
    fn a_server_that_nobody_can_tell_of_is_neither_started_nor_stopped() {
        let mut r = running_on_another_folder(false);
        r.env.insert("SCCACHE_SERVER_PORT".into(), "no-port".into());
        let run = run_folder(&r.env).unwrap();
        std::fs::create_dir_all(&run).unwrap();
        let (who, kids, say) = (look_as(r.bin.program().display().to_string()), |_: u16| false, |_: &str| {});
        let look = test_look(&who, &kids, &say);
        match prepare_look(&r.env, Install::Never, None, &look) {
            Outcome::Off { reason, warn } => assert!(warn && reason.contains("is not known (`no-port` is not a port)"), "{reason}"),
            Outcome::Ready(_) => panic!("nobody knows of a server"),
        }
        probe::set_bypass(&run, "no-port");
        let err = restart_with(&r.env, paddock_testkit::wait::HANG_GUARD, &look).unwrap_err();
        assert!(
            err.contains("is not known") && err.contains("nothing was stopped or started"),
            "{err}"
        );
        assert!(probe::bypass_age(&run, "no-port").is_some());
        assert_eq!(calls(&r.bin), Vec::<String>::new());
    }

    /// Nobody can tell whether the stopped server still listens: that is no end of it, so no new one is started.
    #[cfg(unix)]
    #[test]
    fn a_stopped_server_that_nobody_can_tell_of_is_not_taken_for_gone() {
        let r = running_on_another_folder(false);
        let (who, kids, say) = (look_as(r.bin.program().display().to_string()), |_: u16| false, |_: &str| {});
        let looks = std::cell::Cell::new(0);
        let there = |_: &HashMap<String, String>| {
            looks.set(looks.get() + 1);
            if looks.get() == 1 {
                Listening::Yes
            } else {
                Listening::NotKnown("no answer".into())
            }
        };
        let look = Look {
            listening: &there,
            ..test_look(&who, &kids, &say)
        };
        // clock: expires — the answer stays "not known"
        let err = restart_with(&r.env, Duration::from_millis(200), &look).unwrap_err();
        assert!(err.contains("whether anybody still listens is not known: no answer"), "{err}");
        assert_eq!(calls(&r.bin), ["--stop-server"]);
    }

    /// The old server needs a while for its end: the restart goes on looking, and starts the new one only when the port is free.
    #[cfg(unix)]
    #[test]
    fn the_restart_waits_for_the_end_of_the_server_that_it_stopped() {
        let r = running_on_another_folder(false);
        let stopped = r.bin.dir().join("stopped");
        let Running {
            _held: held,
            env,
            bin,
            _home,
        } = r;
        let (held, looks) = (std::cell::RefCell::new(Some(held)), std::cell::Cell::new(0));
        let me = paddock_proc::ProcessId::of(std::process::id());
        let id = |_: u16| {
            if stopped.try_exists().unwrap() {
                looks.set(looks.get() + 1);
                assert!(
                    !calls(&bin).contains(&"--start-server".to_string()),
                    "no start while the old one is there"
                );
                if looks.get() == 4 {
                    held.take();
                }
            }
            me
        };
        let (who, kids, say) = (look_as(bin.program().display().to_string()), |_: u16| false, |_: &str| {});
        let look = Look {
            listener_id: &id,
            ..test_look(&who, &kids, &say)
        };
        let done = restart_with(&env, paddock_testkit::wait::HANG_GUARD, &look);
        assert!(done.is_ok(), "{done:?}");
        assert!(looks.get() >= 4, "{}", looks.get());
        assert_eq!(calls(&bin), ["--stop-server", "--start-server"]);
    }

    #[cfg(unix)]
    #[test]
    fn the_explicit_restart_leaves_a_server_with_a_compile_running_past_its_max_and_says_so() {
        let r = running_on_another_folder(false);
        let bin = r.bin.program().display().to_string();
        let kids = |_: u16| true;
        let who = look_as(bin);
        let say = |_: &str| {};
        let look = test_look(&who, &kids, &say);
        // clock: expires — a server whose compile never ends
        let err = restart_with(&r.env, Duration::from_millis(200), &look).unwrap_err();
        assert!(err.contains("still busy") && err.contains("left running"), "{err}");
        assert_eq!(calls(&r.bin), Vec::<String>::new());
    }

    #[cfg(unix)]
    #[test]
    fn the_explicit_restart_never_stops_a_server_that_is_not_ours_or_was_set_up_by_a_newer_tool() {
        let r = running_on_another_folder(false);
        let kids = |_: u16| false;
        let say = |_: &str| {};
        let other = look_as("/usr/local/bin/some-other-sccache".to_string());
        let look = test_look(&other, &kids, &say);
        let err = restart_with(&r.env, paddock_testkit::wait::HANG_GUARD, &look).unwrap_err();
        assert!(err.contains("not ours"), "{err}");
        let nobody = |_: u16| None;
        let err = restart_with(&r.env, paddock_testkit::wait::HANG_GUARD, &test_look(&nobody, &kids, &say)).unwrap_err();
        assert!(
            err.contains("is not known") && err.contains("`sudo lsof -nP -iTCP:") && !err.contains("not ours"),
            "{err}"
        );
        let run = run_folder(&r.env).unwrap();
        std::fs::create_dir_all(&run).unwrap();
        std::fs::write(format_file(&run), format!("{}\n", STAMP_FORMAT + 1)).unwrap();
        let who = look_as(r.bin.program().display().to_string());
        let ours = test_look(&who, &kids, &say);
        let err = restart_with(&r.env, paddock_testkit::wait::HANG_GUARD, &ours).unwrap_err();
        assert!(err.contains("newer tool"), "{err}");
        std::fs::write(format_file(&run), "").unwrap();
        let err = restart_with(&r.env, paddock_testkit::wait::HANG_GUARD, &ours).unwrap_err();
        assert!(err.contains("is not known") && err.contains("nothing was stopped"), "{err}");
        assert_eq!(calls(&r.bin), Vec::<String>::new());
    }

    /// The audit that bans every other start: a second way could start the server below a step, or with a mark of who started it.
    #[test]
    fn no_other_code_starts_the_server() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let files = crate::git::git_text(root, &["ls-files", "src/*.rs"]).unwrap();
        let mut found = Vec::new();
        for file in files.lines() {
            let text = std::fs::read_to_string(root.join(file)).unwrap();
            // The `//` lines name it, and a file of tests is no production code.
            let lines = crate::check::lex::rust::production_lines(&text);
            let starts = lines
                .iter()
                .filter(|l| l.contains("\"--start-server\"") && !l.trim_start().starts_with("//"));
            found.extend(starts.map(|l| (file.to_string(), l.trim().to_string())));
        }
        assert_eq!(
            found,
            [(
                "src/local_sccache.rs".to_string(),
                "let ran = run(&call(\"--start-server\").output(Output::File(log.to_path_buf())));".to_string()
            )]
        );
    }

    /// The audit that bans every other stop (user decision 723): the file holds one `--stop-server` call outside its tests, inside `restart_with`.
    #[test]
    fn no_other_code_stops_the_server() {
        let text = include_str!("local_sccache.rs");
        let production = &crate::check::lex::rust::production_lines(text).join("\n");
        let at: Vec<usize> = production.match_indices("call(\"--stop-server\")").map(|(i, _)| i).collect();
        assert_eq!(at.len(), 1, "exactly one stop in production code: {at:?}");
        let start = production.find("fn restart_with").unwrap();
        let end = production.find("fn our_server").unwrap();
        assert!(at[0] > start && at[0] < end, "and it is `restart_with`'s");
        // The probe never stops a server either (it asks, and a person ends a stuck one).
        let probe_text = include_str!("local_sccache/probe.rs");
        let probe_production = &crate::check::lex::rust::production_lines(probe_text).join("\n");
        assert!(!probe_production.contains("--stop-server"), "probe.rs stops nothing");
    }

    #[cfg(unix)]
    #[test]
    fn a_server_that_is_not_our_program_is_still_neither_used_nor_touched() {
        let r = running_on_another_folder(false);
        for install in [Install::OnDemand, Install::Never] {
            match go(&r, install, "/usr/local/bin/some-other-sccache") {
                Outcome::Off { reason, warn } => assert!(warn && reason.contains("does not use this cache"), "{reason}"),
                Outcome::Ready(_) => panic!("not ours"),
            }
        }
        assert_eq!(calls(&r.bin), Vec::<String>::new());
    }

    /// Every older `./dev` compares the stamp text as a whole, so this tool writes it byte for byte as they do (the format lives in its own
    /// file): a stamp of the old code is what this tool wants, and so gives no restart.
    #[test]
    fn the_stamp_is_the_old_codes_text_and_a_stamp_of_the_old_code_gives_no_restart() {
        let local = Backend::Local {
            dir: "/c".into(),
            size: "1G".into(),
        };
        let bases = [("SCCACHE_BASEDIRS".to_string(), "/w/a:/w/b".to_string())];
        assert_eq!(start_stamp(&local, &bases), "bases=/w/a:/w/b\nprefix=\n");
        let old_code_wrote = "bases=/w/a:/w/b\nprefix=\n";
        assert!(!must_restart(true, Some(old_code_wrote), &start_stamp(&local, &bases)));
    }

    #[cfg(unix)]
    #[test]
    fn the_command_line_of_the_process_listening_on_a_private_port_is_read_and_whether_it_has_children() {
        // Each listener is a program of this test that has the socket as its standard input: no sccache, no real server, no cache. The test
        // process itself can't be the one without children: under `cargo test` it holds all tests and what they start.
        // conformance: real-scan — the test asks about a private port of its own; no worktree scan, nothing of the machine's
        for (script, compiles) in [("exec sleep 30", false), ("sleep 30 & wait", true)] {
            let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = held.local_addr().unwrap().port();
            let mut listener = paddock_proc::command("/bin/sh");
            listener.args(["-c", script]).stdin(std::os::fd::OwnedFd::from(held));
            let mut listener = paddock_proc::Supervised::spawn(listener).unwrap();
            // The shell has become or started its `sleep` a moment after it was started itself.
            paddock_testkit::wait::wait_until("the listener is as the script says", || {
                // No answer is one of these moments too: whoever `lsof` named may be gone before `ps` asks.
                let as_said = |c: String| c.contains("sleep 30") && c.contains("wait") == compiles;
                listener_command(port).is_some_and(as_said) && listener_has_children(port) == compiles
            });
            assert_eq!(listener.kill(), paddock_proc::Leftover::Nobody);
        }
        // Nothing listens on a port nobody holds: not measured, so never ours and (for children) taken as busy.
        let free = free_port();
        assert!(listener_command(free).is_none() && listener_has_children(free));
    }

    #[test]
    fn the_listener_is_ours_when_it_runs_a_sccache_binary_of_the_tool_home_in_any_version_and_stats_give_the_request_count() {
        let tools = Path::new("h/tools/sccache");
        for ours in [
            "h/tools/sccache/0.20.1/sccache",
            "h/tools/sccache/0.19.0/sccache",
            "h/tools/sccache/0.20.1/sccache --start-server",
        ] {
            assert!(is_our_program(ours, tools), "{ours}");
        }
        for other in [
            "h/tools/sccache/0.20.1/sccache-other",
            "h/tools/sccache/0.20.1/shim/sccache",
            "h/tools/sccache-x/0.20.1/sccache",
            "usr/local/bin/sccache",
            "",
        ] {
            assert!(!is_our_program(other, tools), "{other}");
        }
        assert_eq!(
            compile_requests("Compile requests                      12\nCache hits 3\n"),
            Some(12)
        );
        assert_eq!(compile_requests("nothing"), None);
    }

    /// The limit itself (a mutation of its arithmetic was missed): 64 MiB, so a log a little under stays and one a little over moves.
    #[test]
    fn the_logs_limit_is_64_mib() {
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("sccache.log");
        let sparse = |len: u64| std::fs::File::create(&log).unwrap().set_len(len).unwrap();
        sparse(63 * 1024 * 1024);
        rotate_log(&log, LOG_LIMIT);
        assert!(log.try_exists().unwrap(), "63 MiB stays");
        sparse(65 * 1024 * 1024);
        rotate_log(&log, LOG_LIMIT);
        assert!(
            !log.try_exists().unwrap() && d.path().join("sccache.log.1").try_exists().unwrap(),
            "65 MiB moves aside"
        );
    }

    #[test]
    fn the_server_log_moves_aside_once_it_passes_its_limit() {
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("sccache.log");
        std::fs::write(&log, vec![b'x'; 100]).unwrap();
        rotate_log(&log, 100);
        assert!(
            log.try_exists().unwrap() && !d.path().join("sccache.log.1").try_exists().unwrap(),
            "at the limit it stays"
        );
        std::fs::write(&log, vec![b'x'; 101]).unwrap();
        std::fs::write(d.path().join("sccache.log.1"), "older").unwrap();
        rotate_log(&log, 100);
        assert!(!log.try_exists().unwrap(), "the next start writes a fresh one");
        assert_eq!(
            std::fs::metadata(d.path().join("sccache.log.1")).unwrap().len(),
            101,
            "one old copy, the older one is gone"
        );
        rotate_log(&log, 100); // no file: nothing happens
    }
}

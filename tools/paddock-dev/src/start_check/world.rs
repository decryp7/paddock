//! The real machine behind the start checks: one function per fixed kind, each over the job's environment and the settings' owners
//! (ER-22): the store's address and key come from `paddock_ci_config::settings::sccache` ([`S3Ci`], [`s3_endpoint`]), the one health
//! look and the one signed-request config are the setup command's own (`ci_setup_rust`), and the Actions cache's address is the one the
//! runner puts in the job's environment. `setup-rust` asks the same functions for the store, so there is one way to look at it.

use super::{Seen, World};
use crate::ci_setup_rust::{
    S3_WRITE_PROBE_BYTES, s3_health_call, s3_health_url, s3_health_verdict, s3_read_probe_config, s3_write_probe_config,
    s3_write_probe_verdict,
};
use crate::health::{CurlReach, Reach, Reacher};
use paddock_ci_config::settings::sccache::{S3Ci, s3_endpoint};
use paddock_ci_config::settings::{EnvMap, Settings};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The variables the runner sets for the job's cache service, in the order they are tried: the cache server, then the results server (the
/// artifact service; the same host and port on a Gitea runner, which is what the job's own artifact steps use).
const ACTIONS_CACHE_VARS: [&str; 2] = ["ACTIONS_CACHE_URL", "ACTIONS_RESULTS_URL"];

/// The longest one signed request of the round trip runs (a hang detector above curl's own `max-time`).
const REQUEST_LIMIT: Duration = Duration::from_secs(30);

/// The store's health look: an unsigned GET of its health path, answering 2xx within curl's own limits ([`s3_health_call`]).
pub fn store_answers(env: &HashMap<String, String>, ssl: bool, endpoint: &str) -> Seen {
    let url = s3_health_url(ssl, endpoint);
    match s3_health_verdict(&url, s3_health_call(&url).run(env, &mut std::io::sink())) {
        Ok(()) => Seen::Ok,
        Err(why) => Seen::Failed(why),
    }
}

/// One signed request to `config`'s URL through curl, the key on standard input only; the answer's text.
fn curl(config: String) -> Result<String, String> {
    let mut cmd = paddock_proc::command("curl");
    cmd.args(["-q", "-K", "-"]);
    paddock_proc::run_bounded_with_input(cmd, config.into_bytes(), paddock_proc::Limits::new(REQUEST_LIMIT))
        .map(|out| out.stdout_text())
        .map_err(|e| format!("curl could not run: {e}"))
}

/// A small object put, read back whole and deleted under the job's own key prefix: the nearest safe equivalent of an upload and a download
/// (it never touches another job's object; the name carries this process id). A store over its quota takes sccache's 13-byte startup check
/// but not this (runs 9381 and 9388), and one that takes the write but loses it fails the read. The delete is tried after any failure.
pub fn store_round_trip(s3: &S3Ci, temp: &Path) -> Seen {
    let scheme = if s3.ssl { "https" } else { "http" };
    let id = std::process::id();
    let url = format!("{scheme}://{}/{}/{}/.paddock-start-check-{id}", s3.endpoint, s3.bucket, s3.prefix);
    let key = (s3.key.0.expose(), s3.key.1.expose());
    let (put, got) = (
        temp.join(format!("start-check-put-{id}")),
        temp.join(format!("start-check-get-{id}")),
    );
    if let Err(e) = std::fs::write(&put, vec![0u8; S3_WRITE_PROBE_BYTES]) {
        return Seen::NotMeasured(format!("the round trip's object cannot be written to {} ({e})", temp.display()));
    }
    let seen = (|| {
        s3_write_probe_verdict(&curl(s3_write_probe_config(&url, key, Some(&put)))?)?;
        let answer = curl(s3_read_probe_config(&url, key, &got))?;
        let status = answer.trim().lines().last().unwrap_or_default().to_string();
        let expect = format!("200 {S3_WRITE_PROBE_BYTES}");
        if status != expect {
            return Err(format!(
                "the store gave back `{status}` for the object it had just taken (expected `{expect}`)"
            ));
        }
        Ok(())
    })();
    // Never left behind, and never read as the verdict: the delete's own answer is not what this check asks.
    let _ = curl(s3_write_probe_config(&url, key, None));
    let _ = (std::fs::remove_file(&put), std::fs::remove_file(&got));
    match seen {
        Ok(()) => Seen::Ok,
        Err(why) => Seen::Failed(why),
    }
}

/// The Actions cache service: any HTTP answer below 500 means it is there (the shell probe's rule, `dev-tool-cache.sh probe`); no answer
/// in time, a refused connection or a 5xx is the finding. Neither variable set: the job has no cache service to ask, not measured.
pub fn actions_cache_seen(env: &HashMap<String, String>, reach: &mut dyn Reacher) -> Seen {
    let Some(url) = ACTIONS_CACHE_VARS.iter().find_map(|k| env.get(*k).filter(|v| !v.trim().is_empty())) else {
        return Seen::NotMeasured(format!("this job has no {} in its environment", ACTIONS_CACHE_VARS.join(" or ")));
    };
    match reach.reach(url.trim()) {
        Reach::Answered(code) if code < 500 => Seen::Ok,
        Reach::Answered(code) => Seen::Failed(format!("the Actions cache service answered HTTP {code}")),
        Reach::Down(why) | Reach::Invalid(why) => Seen::Failed(format!("the Actions cache service did not answer: {why}")),
    }
}

/// The interface names that exist on a Docker host and never inside a container with a network of its own: the default bridge, a
/// user-defined bridge and the host side of a container's pair.
// conformance: no-local-vm — these are interface-name prefixes read from /proc/net/dev; nothing here starts a container or a VM
const HOST_ONLY_INTERFACES: [&str; 3] = ["docker", "br-", "veth"];

/// Whether a job container has a network of its own, from `/proc/net/dev` (Linux, `proc(5)`): a container on the host's network sees the
/// host's interfaces, `docker0`, `br-*` and one `veth*` per other container (run 10728: `network_mode: host` made every job's sccache
/// server collide on one port). `in_container` is whether this process runs in one (`/.dockerenv`); outside one the check does not apply.
pub fn own_network_seen(in_container: Option<bool>, net_dev: Option<&str>) -> Seen {
    match (in_container, net_dev) {
        (Some(true), Some(text)) => {
            let seen: Vec<&str> = text
                .lines()
                .filter_map(|l| l.split_once(':').map(|(n, _)| n.trim()))
                .filter(|n| HOST_ONLY_INTERFACES.iter().any(|p| n.starts_with(p)))
                .collect();
            if seen.is_empty() {
                Seen::Ok
            } else {
                Seen::Failed(format!(
                    "this job container sees the host's network interfaces ({}): it shares the host's network, so its servers can collide with another job's",
                    seen.join(", ")
                ))
            }
        }
        (Some(true), None) => Seen::NotMeasured("the container's /proc/net/dev cannot be read".to_string()),
        (Some(false), _) => {
            Seen::NotApplicable("this job does not run in a container, so it has no container network to share".to_string())
        }
        (None, _) => {
            Seen::NotApplicable("only a Linux job container has a network of its own; this runner runs its jobs on the host".to_string())
        }
    }
}

/// The real machine, over the job's environment.
pub struct Real {
    /// The job's environment.
    pub env: HashMap<String, String>,
    /// `RUNNER_OS` as it is spelled for the store's key prefix, and Rust's `ARCH`.
    pub os: String,
    /// The architecture (Rust's `std::env::consts::ARCH`).
    pub arch: String,
    /// The job's temp folder, for the round trip's object (none: not measured).
    pub temp: Option<PathBuf>,
}

impl Real {
    /// The real machine for the current process.
    pub fn from_process() -> Real {
        let env: HashMap<String, String> = crate::process_env::vars().collect();
        let os = env.get("RUNNER_OS").cloned().unwrap_or_else(|| match std::env::consts::OS {
            "macos" => "macOS".to_string(),
            "windows" => "Windows".to_string(),
            _ => "Linux".to_string(),
        });
        let temp = ["TMPDIR", "RUNNER_TEMP", "TEMP"]
            .iter()
            .find_map(|k| env.get(*k).filter(|v| !v.is_empty()))
            .map(PathBuf::from);
        Real {
            env,
            os,
            arch: std::env::consts::ARCH.to_string(),
            temp,
        }
    }

    /// A release or tag run never reads the store (any branch could have written to it): nothing there is this job's to ask.
    fn tag_run(&self) -> bool {
        self.env.get("GITHUB_REF").is_some_and(|r| r.trim().starts_with("refs/tags/"))
    }
}

/// The CI server the job reports to, asked from the job's own environment: `<GITHUB_SERVER_URL>/api/v1/version`, any answer below 500 is up.
/// Last night's faults sat on the way to this server (action downloads, artifact uploads and job reports stalled: runs 10722, 10725,
/// 10726), so it is looked at from the job, not from the machine that watches it. What it cannot see: the runner's own connection, which
/// carries the log and the job's result.
pub fn ci_server_seen(env: &HashMap<String, String>, reach: &mut dyn Reacher) -> Seen {
    let Some(server) = env
        .get("GITHUB_SERVER_URL")
        .map(|v| v.trim().trim_end_matches('/'))
        .filter(|v| !v.is_empty())
    else {
        return Seen::NotMeasured("this job has no GITHUB_SERVER_URL in its environment".to_string());
    };
    match reach.reach(&format!("{server}/api/v1/version")) {
        Reach::Answered(code) if code < 500 => Seen::Ok,
        Reach::Answered(code) => Seen::Failed(format!("the CI server answered HTTP {code}")),
        Reach::Down(why) | Reach::Invalid(why) => Seen::Failed(format!("the CI server did not answer from this job: {why}")),
    }
}

/// The results service the job uploads its artifacts through (`ACTIONS_RESULTS_URL`), asked with the job's own token
/// (`ACTIONS_RUNTIME_TOKEN`, on curl's standard input only, never an argument or a message): an empty `ListArtifacts` request through the
/// service's own route. Any answer below 500 means the service and its route are there (a 4xx is its answer to an empty request). It
/// uploads nothing, so it leaves no artifact to expire; the nearest safe equivalent of an upload and a read back. What it cannot see:
/// that a large upload body gets through, and the runner's own connection.
pub fn results_service_seen(env: &HashMap<String, String>) -> Seen {
    let (Some(url), Some(token)) = (
        env.get("ACTIONS_RESULTS_URL").map(|v| v.trim()).filter(|v| !v.is_empty()),
        env.get("ACTIONS_RUNTIME_TOKEN").filter(|v| !v.is_empty()),
    ) else {
        return Seen::NotMeasured("this job has no ACTIONS_RESULTS_URL and ACTIONS_RUNTIME_TOKEN in its environment".to_string());
    };
    let route = format!(
        "{}/twirp/github.actions.results.api.v1.ArtifactService/ListArtifacts",
        url.trim_end_matches('/')
    );
    let mut config = crate::curl_config::line("url", &route);
    config.push_str(&crate::curl_config::line("header", &format!("Authorization: Bearer {token}")));
    config.push_str("header = \"Content-Type: application/json\"\ndata = \"{}\"\nsilent\nshow-error\noutput = \"");
    config.push_str(if cfg!(windows) { "NUL" } else { "/dev/null" });
    config.push_str("\"\nconnect-timeout = 4\nmax-time = 8\nwrite-out = \"%{http_code}\"\n");
    let mut cmd = paddock_proc::command("curl");
    cmd.args(["-q", "-K", "-"]);
    match paddock_proc::run_bounded_with_input(cmd, config.into_bytes(), paddock_proc::Limits::new(Duration::from_secs(15))) {
        Err(e) => Seen::Failed(format!("curl could not run: {e}")),
        Ok(out) => match out.stdout_text().trim().parse::<u16>() {
            Ok(code) if (1..500).contains(&code) => Seen::Ok,
            Ok(code) if code >= 500 => Seen::Failed(format!("the results service answered HTTP {code}")),
            _ => Seen::Failed(format!(
                "the results service did not answer from this job: {}",
                out.stderr_text().trim().lines().last().unwrap_or("no answer")
            )),
        },
    }
}

impl World for Real {
    fn server_answers(&self) -> Seen {
        ci_server_seen(&self.env, &mut CurlReach)
    }

    fn round_trip(&self) -> Seen {
        results_service_seen(&self.env)
    }

    fn store_answers(&self) -> Seen {
        if self.tag_run() {
            return Seen::NotMeasured("a tag run never uses the compile-cache store".to_string());
        }
        match s3_endpoint(&Settings::new(&EnvMap(&self.env))) {
            Ok((ssl, endpoint)) => store_answers(&self.env, ssl, &endpoint),
            Err(why) => Seen::NotMeasured(why),
        }
    }

    fn store_round_trip(&self) -> Seen {
        match S3Ci::from_vars(&EnvMap(&self.env), &self.os, &self.arch) {
            Ok(s3) => match &self.temp {
                Some(temp) => store_round_trip(&s3, temp),
                None => {
                    Seen::NotMeasured("the job has no temp folder (TMPDIR, RUNNER_TEMP or TEMP) for the round trip's object".to_string())
                }
            },
            Err(off) => Seen::NotMeasured(off.why),
        }
    }

    fn actions_cache(&self) -> Seen {
        actions_cache_seen(&self.env, &mut CurlReach)
    }

    fn own_network(&self) -> Seen {
        if !cfg!(target_os = "linux") {
            return own_network_seen(None, None);
        }
        own_network_seen(
            Some(Path::new("/.dockerenv").exists()),
            std::fs::read_to_string("/proc/net/dev").ok().as_deref(),
        )
    }

    fn program(&self, argv: &[String], expect: &str) -> Seen {
        let Some((program, args)) = argv.split_first() else {
            return Seen::NotMeasured("the entry names no command".to_string());
        };
        // A check never installs anything (ER-45): rustup must not fetch a toolchain to answer a version question.
        let mut cmd = paddock_proc::command(program);
        cmd.args(args).env("RUSTUP_AUTO_INSTALL", "0");
        match paddock_proc::run_bounded(cmd, paddock_proc::Limits::new(Duration::from_secs(30)).max_output(64 * 1024)) {
            Ok(out) => {
                let text = format!("{}{}", out.stdout_text(), out.stderr_text());
                if out.success() && text.contains(expect) {
                    Seen::Ok
                } else if out.success() {
                    Seen::Failed(format!("`{}` said {:?}, not {expect:?}", argv.join(" "), text.trim()))
                } else {
                    Seen::Failed(format!(
                        "`{}` failed: {}",
                        argv.join(" "),
                        text.trim().lines().last().unwrap_or("no output")
                    ))
                }
            }
            Err(e) => Seen::Failed(format!("`{}` cannot run: {e}", argv.join(" "))),
        }
    }
}

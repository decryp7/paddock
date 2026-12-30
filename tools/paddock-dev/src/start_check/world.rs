//! The real machine behind the start checks: one function per fixed kind, over the job's environment.

use super::{Seen, World};

use std::collections::HashMap;
use std::path::Path;

/// The interface names that exist on a Docker host and never inside a container with a network of its own: the default bridge, a
/// user-defined bridge and the host side of a container's pair.
// conformance: no-local-vm — these are interface-name prefixes read from /proc/net/dev; nothing here starts a container or a VM
const HOST_ONLY_INTERFACES: [&str; 3] = ["docker", "br-", "veth"];

/// Whether a job container has a network of its own, from `/proc/net/dev` (Linux, `proc(5)`): a container on the host's network sees the
/// host's interfaces, `docker0`, `br-*` and one `veth*` per other container (run 10728: `network_mode: host` made every job's sccache
/// server collide on one port). `in_container` is whether this process runs in one (`/.dockerenv`); outside one, and on macOS and Windows
/// (`None`), the check does not apply. The ok text names the interfaces seen: the first CI run gives a real sample.
pub fn own_network_seen(in_container: Option<bool>, net_dev: Option<&str>) -> Seen {
    match (in_container, net_dev) {
        (Some(true), Some(text)) => {
            let names: Vec<&str> = text.lines().filter_map(|l| l.split_once(':').map(|(n, _)| n.trim())).collect();
            let host: Vec<&str> = names
                .iter()
                .copied()
                .filter(|n| HOST_ONLY_INTERFACES.iter().any(|p| n.starts_with(p)))
                .collect();
            if host.is_empty() {
                Seen::Ok(format!("interfaces {}", names.join(", ")))
            } else {
                Seen::Failed(format!(
                    "this job container sees the host's network interfaces ({}): it shares the host's network, so its servers can collide with another job's",
                    host.join(", ")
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

/// What curl is told to ask `route`: its arguments, and its configuration for the standard input, because that has the token. A failure here
/// stops the job, so a slow answer is waited for: only a server that sends nothing is given up.
pub(super) fn asked(route: &str, token: &str) -> (Vec<&'static str>, String) {
    let mut config = crate::curl_config::line("url", route);
    config.push_str(&crate::curl_config::line("header", &format!("Authorization: Bearer {token}")));
    config.push_str("header = \"Content-Type: application/json\"\ndata = \"{}\"\nsilent\nshow-error\noutput = \"");
    config.push_str(if cfg!(windows) { "NUL" } else { "/dev/null" });
    config.push_str("\"\nwrite-out = \"%{http_code}\"\n");
    let args = ["-q", "-K", "-"].into_iter().chain(crate::download::SILENT_SERVER);
    (args.collect(), config)
}

/// The results service the job uploads its artifacts through (`ACTIONS_RESULTS_URL`), asked with the job's own token
/// (`ACTIONS_RUNTIME_TOKEN`, on curl's standard input only, never an argument or a message): an empty `ListArtifacts` request through the
/// service's own route. Gitea answers an empty request 400, and only that is ok: a 401, a redirect or a 5xx is not the service the job
/// uploads through. It uploads nothing, so it leaves no artifact to expire. Under `GITHUB_ACTIONS=true` a missing variable is a failure
/// (the runner did not hand the job its service); elsewhere it is not measured. What it cannot see: a large upload body, the runner's own
/// connection, a fault in the middle of the run.
pub fn results_service_seen(env: &HashMap<String, String>) -> Seen {
    let get = |k: &str| env.get(k).map(|v| v.trim()).filter(|v| !v.is_empty());
    let (Some(url), Some(token)) = (get("ACTIONS_RESULTS_URL"), get("ACTIONS_RUNTIME_TOKEN")) else {
        let why = "this job has no ACTIONS_RESULTS_URL and ACTIONS_RUNTIME_TOKEN in its environment".to_string();
        return if get("GITHUB_ACTIONS") == Some("true") {
            Seen::Failed(why)
        } else {
            Seen::NotMeasured(why)
        };
    };
    let route = format!(
        "{}/twirp/github.actions.results.api.v1.ArtifactService/ListArtifacts",
        url.trim_end_matches('/')
    );
    let (args, config) = asked(&route, token);
    let mut cmd = paddock_proc::command("curl");
    cmd.args(args);
    match paddock_proc::run_bounded_with_input(cmd, config.into_bytes(), paddock_proc::Limits::hang_guarded()) {
        Err(e) => Seen::Failed(format!("curl could not run: {e}")),
        Ok(out) => match out.stdout().text().map(|code| code.trim().parse::<u16>()) {
            Err(cut) => Seen::Failed(format!("what the results service answered is not known: {cut}")),
            Ok(Ok(400)) => Seen::Ok("the results service answered its 400 for an empty request".to_string()),
            Ok(Ok(code)) if code > 0 => Seen::Failed(format!(
                "the results service answered HTTP {code}, not its 400 for an empty request"
            )),
            // conformance: dropped-error — what is no number is no answer, and curl's own last line says why
            _ => Seen::Failed(format!(
                "the results service did not answer from this job: {}",
                out.stderr().shown().trim().lines().last().unwrap_or("no answer")
            )),
        },
    }
}

/// The real machine, over the job's environment.
pub struct Real {
    /// The job's environment.
    pub env: HashMap<String, String>,
}

impl Real {
    /// The real machine for the current process.
    pub fn from_process() -> Real {
        Real {
            env: crate::process_env::vars().collect(),
        }
    }
}

impl World for Real {
    fn results_service(&self) -> Seen {
        results_service_seen(&self.env)
    }

    fn own_network(&self) -> Seen {
        if !cfg!(target_os = "linux") {
            return own_network_seen(None, None);
        }
        let mark = Path::new("/.dockerenv");
        let container = match mark.try_exists() {
            Ok(container) => container,
            Err(e) => {
                return Seen::NotMeasured(format!(
                    "whether this job runs in a container is not known: {} cannot be looked at ({e})",
                    mark.display()
                ));
            }
        };
        own_network_seen(Some(container), crate::look::text(Path::new("/proc/net/dev")).as_deref())
    }
}

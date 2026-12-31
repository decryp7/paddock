//! Requests for the right-click web search (WP-09), the hash search (WP-33) and the startup filter (WP-34). All are queries:
//! the agent builds the text or address, the shell opens a browser on the person's click, and nothing is fetched or
//! uploaded by Dyno.

use crate::agent::{lock, Shared};
use dyno_core::protocol::{AgentError, ErrorCode, Reply, Request};
use dyno_core::read_at::Wants;
use dyno_core::weblinks::{search_seed, search_url, virustotal_url, HashSource};
use std::sync::Arc;

fn bad(msg: impl Into<String>) -> AgentError {
    AgentError::new(ErrorCode::BadRequest, msg)
}

/// The most characters of text a search seed is built from (it is cut to 200 anyway).
const MAX_SEED_INPUT: usize = 4096;

/// The path a hash job reads: the one the person gave, or the program a running process was started from.
pub fn hash_path(shared: &Arc<Shared>, source: HashSource) -> Result<String, AgentError> {
    match source {
        HashSource::Path(p) => Ok(p),
        HashSource::Process(target) => {
            let known = lock(&shared.core)
                .latest
                .processes
                .iter()
                .find(|p| p.reference() == target)
                .map(|p| p.exe.clone());
            // Not in the newest list is not "gone": an agent that just started has none yet. So the system is asked.
            let exe = match known {
                Some(exe) => exe,
                None => lock(&shared.ports.details).details(target)?.process.exe,
            };
            exe.ok_or_else(|| {
                AgentError::new(
                    ErrorCode::AccessDenied,
                    "The system does not tell Dyno which file this process runs from.",
                )
            })
        }
    }
}

/// The shared redactor as the search seed wants it: the text with private details replaced and what was removed, by kind.
fn seed_redact(redactor: &paddock_diag::Redactor) -> impl Fn(&str) -> (String, dyno_core::weblinks::Removed) + '_ {
    move |text| {
        let (out, c) = redactor.text(text);
        (
            out,
            dyno_core::weblinks::Removed {
                home_paths: c.home_paths + c.profile_paths,
                user_names: c.user_names,
                machine_names: c.machine_names,
                emails: c.emails,
                ip_addresses: c.ip_addresses,
            },
        )
    }
}

/// Answers a search, hash or startup-filter request.
pub fn handle(shared: &Arc<Shared>, request: Request, wants: Wants) -> Result<Reply, AgentError> {
    match request {
        Request::SearchSeed { text } => {
            let input: String = text.chars().take(MAX_SEED_INPUT).collect();
            let host = sysinfo::System::host_name().ok();
            let redactor = paddock_diag::Redactor::for_machine_named(&paddock_env::ProcessVars, host.as_deref());
            let redact = seed_redact(&redactor);
            Ok(Reply::SearchSeed(search_seed(&input, &redact)))
        }
        Request::WebSearch { query } => search_url(&query).map(Reply::Url).map_err(|e| bad(e.to_string())),
        Request::VirusTotalUrl { sha256 } => virustotal_url(&sha256).map(Reply::Url).map_err(|e| bad(e.to_string())),
        Request::StartupOverview { filter } => {
            // The list and what it could not read come from one lock, so they describe the same read.
            let (list, unavailable, (btm_via, btm_at), coverage) = {
                let mut startup = lock(&shared.ports.startup);
                if wants == Wants::Anew {
                    startup.refresh();
                }
                let list = startup.list()?;
                (
                    list,
                    startup.unavailable().into_iter().map(|unread| unread.why).collect(),
                    (startup.btm_via(), startup.btm_at()),
                    startup.coverage(),
                )
            };
            let mut overview = dyno_core::startup::overview(list, filter, crate::unusual::current_os())
                .with_btm(btm_via, btm_at)
                .with_coverage(coverage);
            overview.unavailable = unavailable;
            Ok(Reply::StartupOverview(Box::new(overview)))
        }
        other => Err(bad(format!("{other:?} is not a search request."))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_platform::fake::{process, Fake};

    /// An agent that just started has no list of processes yet. That is not "exited".
    #[test]
    fn a_process_that_no_list_holds_yet_is_asked_of_the_system() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = Fake::new();
        let mut runs = process(100, "runner", 1.0);
        runs.exe = Some("/apps/runner".into());
        let mut gone = process(101, "gone", 1.0);
        gone.exe.clone_from(&runs.exe);
        fake.add_process(runs.clone());
        let (shared, _, _) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        assert!(lock(&shared.core).latest.processes.is_empty());
        let path = |p: &dyno_core::process::ProcessSample| hash_path(&shared, HashSource::Process(p.reference()));
        assert_eq!(path(&runs).unwrap(), "/apps/runner");
        assert_eq!(path(&gone).unwrap_err().code, ErrorCode::NotFound);
    }

    #[test]
    fn a_seed_loses_someone_elses_profile_and_the_machine_name_with_the_shared_redactor() {
        let r = paddock_diag::Redactor::for_machine_named(&paddock_env::MapVars::new(), Some("Dana-PC.local"));
        let s = search_seed("crash in C:\\Users\\Dana Lee\\AppData\\x.exe on Dana-PC", &seed_redact(&r));
        assert!(!s.text.contains("Dana") && !s.text.contains("Lee"), "{}", s.text);
        assert_eq!(s.removed, vec!["1 home folder", "1 computer name"]);
    }
}

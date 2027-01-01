//! What a window asks for, without the window: each function checks its arguments, asks the service through [`ServiceClient`] or does work
//! of the app's own (credential store, Gitea API, diagnostics file), and answers with a [`CommandError`] that says what to do. They wait
//! for their answer, so a window calls them off its own thread.

use crate::dto::{ActivityReply, CommandError, CommandErrorCode, ConnectionState, RegisterRequest, StatusReply};
use crate::service_client::{ClientError, ServiceClient};
use crate::{credentials, diagnostics, gitea, service_install};
use pitcrew_core::config::{check_server_url, RunnerConfig};
use pitcrew_core::distribution::RunnerKind;
use pitcrew_core::gitea_api::{job_days, job_hours, with_outcomes, RunDetails};
use pitcrew_core::jobs::JobInfo;
use pitcrew_core::names::RunnerName;
use pitcrew_core::process_policy::KeepFor;
use pitcrew_core::protocol::{DiagnosticsSection, Request, Response, Secret};
use pitcrew_core::time::Timestamp;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The service client, shared by the threads that ask.
pub type SharedClient = Arc<dyn ServiceClient>;

impl From<ClientError> for CommandError {
    fn from(e: ClientError) -> Self {
        match e {
            ClientError::Service(s) => s.into(),
            ClientError::Unavailable(_) => CommandError::new(CommandErrorCode::ServiceUnavailable, e.to_string()),
            ClientError::Mismatch(m) => CommandError::new(CommandErrorCode::ProtocolMismatch, m),
            ClientError::Protocol(_) => CommandError::internal(e.to_string()),
        }
    }
}

pub(crate) fn name(s: &str) -> Result<RunnerName, CommandError> {
    RunnerName::parse(s).map_err(|e| CommandError::bad(e.to_string()))
}

/// Sends a request and turns service errors into command errors.
pub fn ask(client: &dyn ServiceClient, req: Request) -> Result<Response, CommandError> {
    match client.request(req)? {
        Response::Error(e) => Err(e.into()),
        r => Ok(r),
    }
}

fn expect_ok(r: Response) -> Result<(), CommandError> {
    match r {
        Response::Ok => Ok(()),
        other => Err(unexpected(other)),
    }
}

fn unexpected(r: Response) -> CommandError {
    CommandError::internal(format!(
        "the service gave an unexpected answer ({})",
        serde_json::to_string(&r).unwrap_or_default().chars().take(80).collect::<String>()
    ))
}

/// Every runner's status.
pub fn status(client: &dyn ServiceClient) -> Result<StatusReply, CommandError> {
    match ask(client, Request::Status)? {
        Response::Status { runners, service } => Ok(StatusReply { runners, service }),
        other => Err(unexpected(other)),
    }
}

/// A runner action by name.
pub fn action_request(runner: &str, action: &str) -> Result<Request, CommandError> {
    let runner = name(runner)?;
    Ok(match action {
        "start" => Request::Start { runner },
        "stop" => Request::Stop { runner },
        "restart" => Request::Restart { runner },
        "drain" => Request::Drain { runner },
        "resume" => Request::Resume { runner },
        "checkUpdate" => Request::CheckUpdate { runner },
        "applyUpdate" => Request::ApplyUpdate { runner },
        "cancelUpdate" => Request::CancelUpdate { runner },
        other => return Err(CommandError::bad(format!("unknown action {other:?}"))),
    })
}

/// The runner configuration the registration wizard asks for.
pub fn runner_config(req: &RegisterRequest, data_dir: &str) -> Result<RunnerConfig, CommandError> {
    let n = name(&req.runner)?;
    let dir = match req.dir.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(data_dir).join("runners").join(n.as_str()),
    };
    Ok(RunnerConfig {
        name: n,
        kind: RunnerKind::GiteaRunner,
        dir,
        config_file: None,
        labels: req.labels.iter().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect(),
        session: req.session,
        logged_off: req.logged_off,
        server_url: Some(check_server_url(&req.server_url).map_err(CommandError::bad)?),
        enabled: true,
        binary_path: None,
        update: None,
        watchdog: None,
        cleanup: None,
        processes: None,
        env: Default::default(),
    })
}

/// Registers a runner: adds it (unless it exists) and asks the service to register it with the token.
pub fn register(client: &dyn ServiceClient, req: RegisterRequest) -> Result<(), CommandError> {
    register_with(client, req, &|server, token| {
        credentials::set(credentials::REGISTRATION_SERVICE, server, token)
    })
}

/// [`register`], where `remember` keeps the token for a server: only when the user asked for it, and only after it worked.
fn register_with(
    client: &dyn ServiceClient,
    req: RegisterRequest,
    remember: &dyn Fn(&str, &str) -> Result<(), String>,
) -> Result<(), CommandError> {
    let token = Secret::new(&req.token).map_err(CommandError::bad)?;
    let st = status(client)?;
    let cfg = runner_config(&req, &st.service.data_dir)?;
    let runner = cfg.name.clone();
    if !st.runners.iter().any(|r| r.name == runner) {
        expect_ok(ask(client, Request::AddRunner { runner: cfg.clone() })?)?;
    }
    let display_name = req
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(str::to_string);
    expect_ok(ask(
        client,
        Request::Register {
            runner,
            server_url: req.server_url.clone(),
            token: token.clone(),
            display_name,
        },
    )?)?;
    if req.remember_token {
        remember(&req.server_url, token.expose()).map_err(CommandError::internal)?;
    }
    Ok(())
}

/// Reads a server's read token: the credential store in the app ([`stored_token`]), something else in tests.
pub type ReadToken<'a> = &'a dyn Fn(&str) -> Option<String>;

/// The read token kept for `server` in the OS credential store.
pub fn stored_token(server: &str) -> Option<String> {
    credentials::get(credentials::API_SERVICE, server)
}

/// The request for a runner's log after line `after`: at most 2000 lines, whatever is asked.
pub fn logs_request(runner: &str, after: Option<u64>, limit: u32) -> Result<Request, CommandError> {
    Ok(Request::Logs {
        runner: name(runner)?,
        after,
        limit: limit.min(2000),
    })
}

/// The request for a search in a runner's log: a bounded text, at most 1000 lines.
pub fn search_request(runner: &str, query: String, limit: u32) -> Result<Request, CommandError> {
    if query.chars().count() > pitcrew_core::logs::MAX_QUERY_LEN {
        return Err(CommandError::bad("the search is too long"));
    }
    Ok(Request::SearchLogs {
        runner: name(runner)?,
        query,
        limit: limit.min(1000),
    })
}

/// The history summary of a runner, its job outcomes per day (from the Gitea API, when there is a read token for its server in
/// `latest`; `cache` keeps them) and its events.
pub fn activity(
    client: &dyn ServiceClient,
    token: ReadToken<'_>,
    latest: Option<&StatusReply>,
    cache: &Path,
    runner: &str,
    days: u32,
    utc_offset_minutes: i32,
) -> Result<ActivityReply, CommandError> {
    let n = name(runner)?;
    let server = latest.and_then(|s| s.runners.iter().find(|r| r.name == n).and_then(|r| r.server_url.clone()));
    let (mut summary, events) = match ask(
        client,
        Request::History {
            runner: n,
            days,
            utc_offset_minutes,
        },
    )? {
        Response::History { summary, events } => (summary, events),
        other => return Err(unexpected(other)),
    };
    let token = server.as_deref().and_then(token);
    let details = gitea::outcomes(cache, &summary.recent_jobs, token.as_deref());
    let job_days = job_days(&summary.recent_jobs, &details, summary.to, days, utc_offset_minutes);
    let job_hours = job_hours(&summary.recent_jobs, &details, summary.to, 24, utc_offset_minutes);
    summary.recent_jobs = with_outcomes(&summary.recent_jobs, &details);
    Ok(ActivityReply {
        summary,
        job_days,
        job_hours,
        events,
        has_api_token: token.is_some(),
    })
}

/// The job that `runner` works on in `latest`, with the read token for its server: the server the job names, else the runner's.
/// `None` without a job or a token.
pub fn job_to_look_up(latest: Option<&StatusReply>, token: ReadToken<'_>, runner: &str) -> Result<Option<(JobInfo, String)>, CommandError> {
    let n = name(runner)?;
    let Some(r) = latest.and_then(|s| s.runners.iter().find(|r| r.name == n)) else {
        return Ok(None);
    };
    let Some(job) = &r.current_job else { return Ok(None) };
    let server = job.info.server.as_deref().or(r.server_url.as_deref());
    Ok(server.and_then(token).map(|t| (job.info.clone(), t)))
}

/// The run of the job that `runner` works on, from the Gitea API; `None` when there is nothing to ask or no token to ask with.
pub fn current_run(latest: Option<&StatusReply>, token: ReadToken<'_>, runner: &str) -> Result<Option<RunDetails>, CommandError> {
    match job_to_look_up(latest, token, runner)? {
        Some((job, token)) => gitea::run_details(&job, &token).map_err(|e| CommandError::new(CommandErrorCode::ServiceUnavailable, e)),
        None => Ok(None),
    }
}

/// Installs the service (UAC, Login Items approval) and then remembers in the app's data folder which version did it.
pub fn install_and_note(data_dir: Option<&Path>) -> Result<(), CommandError> {
    install_then(service_install::install, || {
        if let Some(dir) = data_dir {
            service_install::note_registered(dir);
        }
    })
}

/// `note` only after `install` worked: a version that is noted is not repaired at the next start.
fn install_then(install: impl FnOnce() -> Result<(), CommandError>, note: impl FnOnce()) -> Result<(), CommandError> {
    install()?;
    note();
    Ok(())
}

/// Writes the redacted diagnostics bundle into `dir` and returns its path. A service that does not answer is no reason to have none:
/// what it said stands in `service-error.txt` instead.
pub fn write_diagnostics(
    client: &dyn ServiceClient,
    dir: &Path,
    version: &str,
    connection: &ConnectionState,
    now: Timestamp,
) -> Result<String, CommandError> {
    let error = |text: String| {
        vec![DiagnosticsSection {
            name: "service-error.txt".into(),
            text,
        }]
    };
    let mut sections = match client.request(Request::Diagnostics) {
        Ok(Response::Diagnostics { sections }) => sections,
        Ok(other) => error(format!("{other:?}")),
        Err(e) => error(e.to_string()),
    };
    sections.push(DiagnosticsSection {
        name: "app.txt".into(),
        text: format!("Pitcrew app {version}\nplatform: {}\nconnection: {connection:?}\n", platform_name()),
    });
    let stamp = pitcrew_core::time::format_rfc3339(now).replace([':', '.'], "-");
    diagnostics::write_bundle(dir, &stamp, &sections)
        .map(|p| p.display().to_string())
        .map_err(CommandError::internal)
}

/// Opens `url` (e.g. a run's page) with `open`, when it is a plain http(s) link; nothing else is opened.
pub fn open_link(url: &str, open: impl FnOnce(&str) -> Result<(), String>) -> Result<(), CommandError> {
    check_link(url)?;
    open(url).map_err(CommandError::internal)
}

fn check_link(url: &str) -> Result<(), CommandError> {
    if !(url.starts_with("https://") || url.starts_with("http://")) || url.len() > 2048 || url.chars().any(char::is_control) {
        return Err(CommandError::bad("only http(s) links can be opened"));
    }
    Ok(())
}

/// The log file of a runner that the service reports.
pub fn log_file(latest: Option<&StatusReply>, runner: &str) -> Result<PathBuf, CommandError> {
    let n = name(runner)?;
    let r = latest
        .and_then(|s| s.runners.iter().find(|r| r.name == n))
        .ok_or_else(|| CommandError::new(CommandErrorCode::UnknownRunner, format!("no runner is named {n}")))?;
    Ok(PathBuf::from(&r.dir).join("logs").join(pitcrew_core::layout::LOG_FILE))
}

/// The system's name, as the diagnostics give it.
pub fn platform_name() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

/// The request behind stopping a process of a runner's tree (the service checks the tree).
pub fn stop_process_request(runner: &str, pid: u32, started_at: u64, allow_runner: bool) -> Result<Request, CommandError> {
    if pid <= 1 {
        return Err(CommandError::bad("that is a system process"));
    }
    Ok(Request::StopProcess {
        runner: name(runner)?,
        pid,
        started_at: Timestamp(started_at),
        allow_runner,
    })
}

/// The request behind keeping a leftover longer.
pub fn keep_process_request(runner: &str, pid: u32, started_at: u64, extra: KeepFor) -> Result<Request, CommandError> {
    extra.validate().map_err(CommandError::bad)?;
    Ok(Request::KeepProcess {
        runner: name(runner)?,
        pid,
        started_at: Timestamp(started_at),
        extra,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_data::{history, info, job, runner, status_of, Fake, Server};
    use pitcrew_core::protocol::{ErrorCode, RunnerSnapshot, ServiceError};

    fn req(token: &str, remember: bool) -> RegisterRequest {
        serde_json::from_value(serde_json::json!({
            "runner": "mac-mini", "serverUrl": "https://git.example.com", "token": token, "displayName": " ",
            "labels": ["macos-latest", " "], "dir": null, "session": "interactive", "loggedOff": "wait", "rememberToken": remember
        }))
        .unwrap()
    }

    #[test]
    fn actions_are_parsed_and_unknown_ones_refused() {
        assert!(matches!(action_request("a", "drain"), Ok(Request::Drain { .. })));
        for a in ["start", "stop", "restart", "resume", "checkUpdate", "applyUpdate", "cancelUpdate"] {
            assert!(action_request("a", a).is_ok());
        }
        assert_eq!(action_request("a", "rm -rf").unwrap_err().code, CommandErrorCode::BadRequest);
        assert_eq!(action_request("../x", "start").unwrap_err().code, CommandErrorCode::BadRequest);
    }

    #[test]
    fn registration_adds_then_registers_without_storing_the_token() {
        let fake = Fake::new(|r| {
            Ok(match r {
                Request::Status => Response::Status {
                    runners: vec![],
                    service: info(),
                },
                _ => Response::Ok,
            })
        });
        register(&fake, req("tok123", false)).unwrap();
        let sent = fake.sent.lock().unwrap();
        let Request::AddRunner { runner } = &sent[1] else {
            panic!("{sent:?}")
        };
        assert_eq!(runner.dir, PathBuf::from("/data").join("runners").join("mac-mini"));
        assert_eq!(runner.labels, vec!["macos-latest".to_string()]);
        let Request::Register { display_name, token, .. } = &sent[2] else {
            panic!()
        };
        assert_eq!(display_name, &None);
        assert_eq!(token.expose(), "tok123");
        assert!(register(&fake, req("bad token", false)).is_err());
    }

    /// Registers with a service that knows `known` and refuses `refuse`; gives what was asked and what was remembered.
    fn registered(known: Vec<RunnerSnapshot>, refuse: &'static str, req: RegisterRequest) -> (bool, Vec<&'static str>, Vec<String>) {
        let word = |r: &Request| match r {
            Request::Status => "status",
            Request::AddRunner { .. } => "add",
            Request::Register { .. } => "register",
            _ => "other",
        };
        let fake = Fake::new(move |r| {
            Ok(match r {
                _ if word(r) == refuse => Response::Error(ServiceError::new(ErrorCode::Busy, "later")),
                Request::Status => Response::Status {
                    runners: known.clone(),
                    service: info(),
                },
                _ => Response::Ok,
            })
        });
        let remembered = std::cell::RefCell::new(vec![]);
        let remember = |server: &str, token: &str| {
            remembered.borrow_mut().push(format!("{server} {token}"));
            Ok(())
        };
        let ok = register_with(&fake, req, &remember).is_ok();
        let asked = fake.sent.lock().unwrap().iter().map(word).collect();
        (ok, asked, remembered.into_inner())
    }

    #[test]
    fn a_registration_token_is_remembered_only_when_asked_and_after_it_worked() {
        let all = vec!["status", "add", "register"];
        let kept = vec!["https://git.example.com tok".to_string()];
        assert_eq!(registered(vec![], "", req("tok", true)), (true, all.clone(), kept.clone()));
        assert_eq!(registered(vec![], "", req("tok", false)), (true, all.clone(), vec![]));
        assert_eq!(registered(vec![], "register", req("tok", true)), (false, all, vec![]));
        assert_eq!(registered(vec![], "add", req("tok", true)), (false, vec!["status", "add"], vec![]));
        let known = vec![runner("mac-mini")];
        assert_eq!(registered(known, "", req("tok", true)), (true, vec!["status", "register"], kept));
        let mut bad = req("tok", true);
        bad.server_url = "ftp://git.example.com".into();
        assert_eq!(registered(vec![], "", bad), (false, vec!["status"], vec![]), "nothing is added");
    }

    #[test]
    fn errors_are_typed_for_the_ui() {
        let unavailable = Fake::unavailable();
        assert_eq!(status(&unavailable).unwrap_err().code, CommandErrorCode::ServiceUnavailable);
        let refused = Fake::new(|_| Ok(Response::Error(ServiceError::new(ErrorCode::Busy, "later"))));
        assert_eq!(status(&refused).unwrap_err().code, CommandErrorCode::Busy);
        let odd = Fake::new(|_| Ok(Response::Ok));
        assert_eq!(status(&odd).unwrap_err().code, CommandErrorCode::Internal);
        assert_eq!(
            CommandError::from(ClientError::Mismatch("m".into())).code,
            CommandErrorCode::ProtocolMismatch
        );
        assert_eq!(
            CommandError::from(ClientError::Protocol("p".into())).code,
            CommandErrorCode::Internal
        );
        assert!(matches!(platform_name(), "windows" | "macos" | "linux"));
    }

    #[test]
    fn process_requests_are_parsed_and_system_processes_refused() {
        assert!(matches!(
            stop_process_request("build-pc", 42, 1000, false).unwrap(),
            Request::StopProcess {
                pid: 42,
                allow_runner: false,
                ..
            }
        ));
        assert!(stop_process_request("build-pc", 1, 1000, true).is_err());
        assert!(stop_process_request("../etc", 42, 1000, false).is_err());
        let keep = keep_process_request("build-pc", 42, 1000, KeepFor::hours(1)).unwrap();
        assert!(matches!(keep, Request::KeepProcess { pid: 42, .. }));
        let bad = KeepFor {
            amount: 0,
            unit: pitcrew_core::process_policy::TimeUnit::Hours,
        };
        assert!(keep_process_request("build-pc", 42, 1000, bad).is_err());
        assert!(keep_process_request("x y", 42, 1000, KeepFor::hours(1)).is_err());
    }

    #[test]
    fn service_errors_reach_the_ui_with_their_message() {
        let c = Fake::new(|_| {
            Ok(Response::Error(ServiceError::new(
                ErrorCode::BadRequest,
                "not part of this runner's process tree",
            )))
        });
        let r = ask(&c, stop_process_request("a", 5, 1000, false).unwrap());
        assert!(r.unwrap_err().message.contains("process tree"));
    }

    const SERVER: &str = "https://git.example.com";

    #[test]
    fn a_log_is_asked_for_in_bounded_parts() {
        let Ok(Request::Logs { limit, after, .. }) = logs_request("a", Some(3), 9999) else {
            panic!()
        };
        assert_eq!((limit, after), (2000, Some(3)));
        let Ok(Request::SearchLogs { limit, .. }) = search_request("a", "x".repeat(pitcrew_core::logs::MAX_QUERY_LEN), 9999) else {
            panic!()
        };
        assert_eq!(limit, 1000);
        let long = search_request("a", "x".repeat(pitcrew_core::logs::MAX_QUERY_LEN + 1), 1);
        assert_eq!(long.unwrap_err().message, "the search is too long");
        assert!(logs_request("../a", None, 1).is_err());
    }

    #[test]
    fn the_activity_asks_for_the_token_of_the_runners_own_server_and_does_without() {
        let dir = paddock_testkit::canonical_tempdir();
        let client = Fake::new(|_| Ok(history(Timestamp(1_800_000_000_000))));
        let mut a = runner("a");
        a.server_url = Some(SERVER.into());
        let latest = status_of(vec![runner("b"), a]);
        let asked = std::cell::RefCell::new(vec![]);
        let token = |s: &str| {
            asked.borrow_mut().push(s.to_string());
            Some("t".to_string())
        };
        let cache = dir.join("job-outcomes.json");
        let r = activity(&client, &token, Some(&latest), &cache, "a", 1, 0).unwrap();
        assert!(r.has_api_token);
        assert_eq!((r.summary.recent_jobs.len(), r.job_hours.len()), (1, 24));
        assert_eq!(*asked.borrow(), [SERVER]);
        for (latest, name) in [(Some(&latest), "b"), (None, "a")] {
            assert!(!activity(&client, &token, latest, &cache, name, 1, 0).unwrap().has_api_token);
        }
        assert_eq!(asked.borrow().len(), 1, "a server that is not known has no token");
        assert!(activity(&Fake::unavailable(), &token, None, &cache, "a", 1, 0).is_err());
    }

    #[test]
    fn the_activity_and_the_run_come_from_the_runners_server() {
        let dir = paddock_testkit::canonical_tempdir();
        let server = Server::start(200, r#"{"conclusion":"failure","display_title":"Fix it"}"#);
        let mut busy = runner("a");
        busy.server_url = Some(server.url.clone());
        busy.current_job = Some(job("owner/app"));
        let url = server.url.clone();
        if let Some(j) = &mut busy.current_job {
            (j.info.server, j.info.run_id) = (Some(url.clone()), Some(3));
        }
        let latest = status_of(vec![busy]);
        let client = Fake::new(move |_| {
            let mut h = history(Timestamp(1_800_000_000_000));
            if let Response::History { summary, .. } = &mut h {
                summary.recent_jobs[0].info.server = Some(url.clone());
            }
            Ok(h)
        });
        let token = |_: &str| Some("t0k".to_string());
        let cache = dir.join("job-outcomes.json");
        let got = activity(&client, &token, Some(&latest), &cache, "a", 1, 0).unwrap();
        let outcome = |a: &ActivityReply| serde_json::to_value(&a.summary.recent_jobs[0]).unwrap()["outcome"].clone();
        assert_eq!(outcome(&got), "failure");
        assert_eq!(
            current_run(Some(&latest), &token, "a").unwrap().unwrap().title.as_deref(),
            Some("Fix it")
        );
        let asked = server.asked();
        assert_eq!(asked.len(), 2, "{asked:?}");
        assert!(
            asked[0].contains("/actions/jobs/7 ") && asked[1].contains("/actions/runs/3 "),
            "{asked:?}"
        );
        assert!(
            asked.iter().all(|r| r.to_lowercase().contains("authorization: token t0k")),
            "{asked:?}"
        );
        // The next time the outcome comes from the cache.
        let again = activity(&client, &token, Some(&latest), &cache, "a", 1, 0).unwrap();
        assert_eq!((outcome(&again).as_str(), server.asked().len()), (Some("failure"), 2));
    }

    #[test]
    fn a_job_is_looked_up_at_its_own_server_else_the_runners_and_only_with_a_token() {
        let token = |s: &str| (s == SERVER).then(|| "t".to_string());
        let mut busy = runner("a");
        busy.current_job = Some(job("owner/app"));
        let of = |r: &RunnerSnapshot| job_to_look_up(Some(&status_of(vec![r.clone()])), &token, "a").unwrap();
        assert_eq!(of(&busy), None, "no server is known");
        busy.server_url = Some(SERVER.into());
        assert_eq!(of(&busy).unwrap().1, "t");
        let mut other = busy.clone();
        if let Some(j) = &mut other.current_job {
            j.info.server = Some("https://other.example.com".into());
        }
        assert_eq!(of(&other), None, "the job's own server counts, and it has no token");
        busy.current_job = None;
        assert_eq!(of(&busy), None);
        assert_eq!(job_to_look_up(None, &token, "a").unwrap(), None);
        assert!(job_to_look_up(None, &token, "../a").is_err());
        assert_eq!(current_run(None, &token, "a").unwrap(), None);
    }

    #[test]
    fn a_version_is_noted_only_after_the_service_was_installed() {
        let noted = std::cell::Cell::new(0);
        let note = || noted.set(noted.get() + 1);
        assert!(install_then(|| Err(CommandError::bad("no")), note).is_err());
        assert_eq!(noted.get(), 0);
        install_then(|| Ok(()), note).unwrap();
        assert_eq!(noted.get(), 1);
    }

    fn bundle(client: &dyn ServiceClient) -> String {
        use std::io::Read;
        let dir = paddock_testkit::canonical_tempdir();
        let connection = ConnectionState::Unavailable { message: "m".into() };
        let path = write_diagnostics(client, &dir, "1.2.3", &connection, Timestamp(0)).unwrap();
        assert!(path.ends_with("pitcrew-diagnostics-1970-01-01T00-00-00-000Z.zip"), "{path}");
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
        let mut all = String::new();
        for i in 0..zip.len() {
            let mut f = zip.by_index(i).unwrap();
            all.push_str(&format!("[{}]", f.name().unwrap()));
            f.read_to_string(&mut all).unwrap();
        }
        all
    }

    #[test]
    fn a_bundle_is_written_even_when_the_service_does_not_answer() {
        let app = "[app.txt]Pitcrew app 1.2.3\nplatform: ";
        let good = bundle(&Fake::new(|_| {
            Ok(Response::Diagnostics {
                sections: vec![DiagnosticsSection {
                    name: "status.json".into(),
                    text: "{}".into(),
                }],
            })
        }));
        assert!(good.starts_with("[status.json]{}") && good.contains(app), "{good}");
        let silent = bundle(&Fake::unavailable());
        assert!(
            silent.starts_with("[service-error.txt]The Pitcrew service is not running") && silent.contains(app),
            "{silent}"
        );
        assert!(silent.contains("connection: Unavailable"), "{silent}");
        let odd = bundle(&Fake::new(|_| Ok(Response::Ok)));
        assert!(odd.starts_with("[service-error.txt]Ok") && odd.contains(app), "{odd}");
    }

    #[test]
    fn only_plain_web_links_are_opened() {
        let opened = std::cell::RefCell::new(vec![]);
        let open = |url: &str| {
            opened.borrow_mut().push(url.to_string());
            Ok(())
        };
        let good = ["https://git.example.com/a/b/actions/runs/1", "http://localhost/x"];
        for url in good {
            open_link(url, open).unwrap();
        }
        let long = format!("https://a/{}", "b".repeat(2048));
        for bad in ["file:///etc/passwd", "javascript:alert(1)", "", "HTTPS://x", "https://a\n", &long] {
            assert_eq!(open_link(bad, open).unwrap_err().code, CommandErrorCode::BadRequest, "{bad}");
        }
        assert_eq!(*opened.borrow(), good);
        assert_eq!(open_link(good[0], |_| Err("no browser".into())).unwrap_err().message, "no browser");
    }

    #[test]
    fn the_log_shown_is_that_of_a_runner_the_service_reports() {
        let latest = status_of(vec![runner("a")]);
        let log = log_file(Some(&latest), "a").unwrap();
        assert_eq!(
            log,
            PathBuf::from(&latest.runners[0].dir)
                .join("logs")
                .join(pitcrew_core::layout::LOG_FILE)
        );
        for latest in [Some(&latest), None] {
            assert_eq!(log_file(latest, "b").unwrap_err().code, CommandErrorCode::UnknownRunner);
        }
        assert_eq!(log_file(Some(&latest), "../a").unwrap_err().code, CommandErrorCode::BadRequest);
    }
}

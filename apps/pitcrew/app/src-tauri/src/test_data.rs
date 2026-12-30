//! What the tests of several modules share: a service that answers from a list of rules, and a runner that nothing is wrong with.

use crate::dto::StatusReply;
use crate::service_client::{ClientError, ServiceClient};
use pitcrew_core::jobs::{CurrentJob, FinishedJob, JobInfo};
use pitcrew_core::protocol::{Request, Response, RunnerSnapshot, ServiceInfo};
use pitcrew_core::time::Timestamp;
use std::sync::Mutex;

type Answer = Box<dyn Fn(&Request) -> Result<Response, ClientError> + Send + Sync>;

/// A service that answers what `answer` says and keeps what it was asked.
pub struct Fake {
    pub sent: Mutex<Vec<Request>>,
    answer: Answer,
}

impl Fake {
    pub fn new(answer: impl Fn(&Request) -> Result<Response, ClientError> + Send + Sync + 'static) -> Self {
        Fake {
            sent: Mutex::default(),
            answer: Box::new(answer),
        }
    }

    pub fn unavailable() -> Self {
        Fake::new(|_| Err(ClientError::Unavailable("no pipe".into())))
    }
}

impl ServiceClient for Fake {
    fn request(&self, r: Request) -> Result<Response, ClientError> {
        let a = (self.answer)(&r);
        self.sent.lock().unwrap().push(r);
        a
    }
}

pub fn info() -> ServiceInfo {
    ServiceInfo {
        version: "0.1.0".into(),
        started_at: Timestamp(0),
        data_dir: "/data".into(),
        config_problems: vec![],
        read_only: false,
        machine: None,
        own_cpu_permille: 0,
        own_mem_bytes: 0,
    }
}

/// An idle, stopped-by-nobody runner without a job.
pub fn runner(name: &str) -> RunnerSnapshot {
    serde_json::from_value(serde_json::json!({
        "name": name, "kind": pitcrew_core::distribution::RunnerKind::GiteaRunner, "status": pitcrew_core::health::RunnerStatus::Idle,
        "enabled": true, "pending": null, "session": pitcrew_core::session::SessionState::UserSession, "runningSince": 1000,
        "nextStartAt": null, "restarts24h": 0, "problem": null, "currentJob": null, "currentVersion": null, "latestVersion": null,
        "checkedAt": null, "updateTarget": null, "lastUpdate": null, "updatePhase": pitcrew_core::update::machine::UpdatePhase::Idle,
        "updatePolicy": pitcrew_core::update::policy::UpdatePolicy::default(), "managedBinary": true, "dir": "/runners/a", "labels": [],
        "serverUrl": null, "sessionMode": pitcrew_core::config::SessionMode::Interactive, "disk": null, "nextCleanupAt": null
    }))
    .unwrap()
}

pub fn status_of(runners: Vec<RunnerSnapshot>) -> StatusReply {
    StatusReply { runners, service: info() }
}

/// A job in `repository`, without a server, so nothing can be asked about it.
pub fn job(repository: &str) -> CurrentJob {
    CurrentJob {
        info: JobInfo {
            repository: Some(repository.into()),
            job: Some("build".into()),
            job_id: Some(7),
            ..JobInfo::default()
        },
        started_at: Timestamp(1000),
    }
}

/// A runner's history with one finished job.
pub fn history(to: Timestamp) -> Response {
    let mut summary = pitcrew_core::history::summarize(&Default::default(), to, 1, 0);
    summary.recent_jobs = vec![FinishedJob {
        info: job("owner/app").info,
        started_at: Timestamp(to.0 - 2000),
        finished_at: Timestamp(to.0 - 1000),
        outcome: None,
        peak_cpu_permille: 0,
        peak_mem_bytes: 0,
        leftovers: 0,
    }];
    Response::History { summary, events: vec![] }
}

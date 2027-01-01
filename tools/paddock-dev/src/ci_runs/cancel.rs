// ci-runs-reader: reads one run by id to find its own cancel_url, and names how a finished one ended; it gives no pass/fail verdict (`ci cancel`)
//! `ci cancel <run-id>`: stops one CI run by the handle `./dev ci dispatch` printed (`run <id>`), never "the newest run" (ER-51).
//!
//! The run is read (`GET .../actions/runs/<id>`), its own `cancel_url` is checked (same server, `.../actions/runs/<id>/cancel`, the id
//! asked for: foreign text is data, ER-54) and only that URL is posted to. A run that already finished gets no post. A cancelled
//! run is never a pass. It is a red when one of its jobs had shown a real red before ([`super::first_red::shown`]), else "not measured"
//! (ER-33), and this command says so. The read-only triage never cancels ([`super::triage`] asserts it); cancelling is this command alone, so a landing's flow
//! uses it when a slow local row fails while CI runs beside it (ER-53).
//!
//! `--force` ([`force_run`]) ends a run that the server forgot ([`super::forgotten`]), and no other one. The ordinary cancel answers 200 there and
//! changes nothing, because no job is left that a runner could stop.

use super::client::{Client, JobTimes, is_publish_job};
use super::forgotten::{Standing, forgotten};
use crate::health::{Healthz, Reacher, fails, healthz_url};
use crate::http::Http;
use serde_json::Value;

/// What `ci cancel` did.
#[derive(Debug, Clone, PartialEq)]
pub enum Cancelled {
    /// The cancel request was sent for the run.
    Sent {
        /// The run.
        run: u64,
    },
    /// The run had already finished: nothing was sent.
    AlreadyFinished {
        /// The run.
        run: u64,
        /// How it ended, in the server's word; empty when the server doesn't say.
        conclusion: String,
    },
    /// With `--force`: the ordinary cancel was enough, and the jobs that were left run or have ended.
    GoesOn {
        /// The run.
        run: u64,
    },
    /// With `--force`: the server ended the run.
    Ended {
        /// The run.
        run: u64,
    },
}

impl Cancelled {
    /// The one line the command prints.
    pub fn line(&self) -> String {
        match self {
            Cancelled::Sent { run } => {
                format!("run {run}: cancel sent; the run is never a pass, and it stays red if one of its jobs had shown a real red")
            }
            Cancelled::AlreadyFinished { run, conclusion } => {
                let ended = match conclusion.as_str() {
                    "success" => "it is green",
                    "failure" => "it failed",
                    "cancelled" => "it was cancelled",
                    "" => "how it ended is not known",
                    other => &format!("it ended as \"{other}\""),
                };
                format!("run {run}: already finished ({ended}); nothing was cancelled")
            }
            Cancelled::GoesOn { run } => {
                format!("run {run}: cancel sent, and that was enough: its last jobs are handed out again and the run ends by itself")
            }
            Cancelled::Ended { run } => format!("run {run}: ended by force; it counts as cancelled, not as passed"),
        }
    }
}

/// The `cancel_url` of the run, checked against the run asked for.
fn own_cancel_url(run: &Value, api: &str, id: u64) -> Result<String, String> {
    let got = run["id"].as_u64().ok_or("the run has no id")?;
    if got != id {
        return Err(format!("the server answered run {got} for run {id}: nothing was sent"));
    }
    let url = run["cancel_url"].as_str().ok_or("the run has no cancel_url")?;
    let want = format!("{api}/runs/{id}/cancel");
    if url != want {
        return Err(format!("the run's cancel_url ({url}) is not {want}: nothing was sent"));
    }
    Ok(url.to_string())
}

/// How a finished run ended; `None` while it goes on.
fn end_of(run: &Value) -> Option<String> {
    let status = run["status"].as_str().unwrap_or("");
    matches!(status, "completed" | "success" | "failure" | "cancelled" | "skipped").then(|| {
        // A finished run reads as "completed" with its end in `conclusion`; in the older form the status itself is the end.
        let older = if status == "completed" { "" } else { status };
        run["conclusion"].as_str().filter(|c| !c.is_empty()).unwrap_or(older).to_string()
    })
}

/// Why [`force_run`] did not end the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotForced {
    /// The run may not be ended this way; the reason. It says so when the ordinary cancel was sent already.
    Refused(String),
    /// Something could not be read or sent, or the run still isn't ended.
    NotMeasured(String),
}

/// How long the server has to hand out the next job, or to end the run, before it is asked again. A job normally comes after 1 s.
const SETTLES: std::time::Duration = std::time::Duration::from_secs(15);

/// Where the server is and who asks.
pub struct Target<'a> {
    /// The server's address.
    pub server: &'a str,
    /// The repository, `owner/name`.
    pub repo: &'a str,
    /// The token; never printed.
    pub token: &'a str,
}

/// Ends run `id`, which the server forgot: first the ordinary cancel, and when the run still stands, the server's `force-cancel`. Nothing is sent
/// while a part of the server fails or its health is not known (a run started again would stand still too), for a run that doesn't stand
/// still, and for one that has begun to publish. `pause` waits that long; `now` is the time in microseconds.
pub fn force_run(
    http: &mut dyn Http,
    reach: &mut dyn Reacher,
    on: &Target<'_>,
    id: u64,
    now: &dyn Fn() -> i64,
    pause: &mut dyn FnMut(std::time::Duration),
) -> Result<Cancelled, NotForced> {
    use NotForced::{NotMeasured, Refused};
    match reach.healthz(&healthz_url(on.server)) {
        Healthz::Pass => {}
        Healthz::Fails(parts) => {
            return Err(Refused(format!(
                "the CI server is ill: {}. A run started again would stand still too. Ask the user to repair that program first",
                fails(&parts)
            )));
        }
        Healthz::Unknown(why) => return Err(NotMeasured(format!("whether the CI server works is not known: {why}"))),
    }
    let api = format!("{}/api/v1/repos/{}/actions", on.server.trim_end_matches('/'), on.repo);
    let address = format!("{api}/runs/{id}");
    let run = http.get_json(&address, on.token).map_err(NotMeasured)?;
    let cancel = own_cancel_url(&run, &api, id).map_err(NotMeasured)?;
    if let Some(conclusion) = end_of(&run) {
        return Ok(Cancelled::AlreadyFinished { run: id, conclusion });
    }
    match stands(http, on, id, now())? {
        Standing::Still { .. } | Standing::No => {}
        Standing::No if now() == 0 => {
            return Err(Refused(
                "it doesn't stand still: a job of it is queued or running, or its last one ended less than 5 minutes ago. Without --force it is cancelled the ordinary way".into(),
            ));
        }
        Standing::Unknown(why) => return Err(NotMeasured(format!("whether it stands still is not known: {why}"))),
    }
    http.post_json(&cancel, on.token, &serde_json::json!({})).map_err(NotMeasured)?;
    pause(SETTLES);
    if end_of(&http.get_json(&address, on.token).map_err(NotMeasured)?).is_some() {
        return Ok(Cancelled::Sent { run: id });
    }
    let after = stands(http, on, id, now()).map_err(|e| match e {
        Refused(why) => Refused(format!("the ordinary cancel was sent, and nothing more: {why}")),
        other => other,
    })?;
    match after {
        Standing::Still { .. } => {}
        Standing::No => return Ok(Cancelled::GoesOn { run: id }),
        Standing::Unknown(why) => {
            return Err(NotMeasured(format!(
                "the ordinary cancel was sent; whether that was enough is not known: {why}"
            )));
        }
    }
    // Only the last word of the address that was checked above is another one.
    let force = format!("{}force-cancel", cancel.trim_end_matches("cancel"));
    http.post_json(&force, on.token, &serde_json::json!({})).map_err(NotMeasured)?;
    pause(SETTLES);
    let run = http.get_json(&address, on.token).map_err(NotMeasured)?;
    match end_of(&run) {
        Some(_) => Ok(Cancelled::Ended { run: id }),
        None => Err(NotMeasured(
            "both cancels were sent, and the server still shows it as unfinished".into(),
        )),
    }
}

/// Whether run `id` stands still, from one read of its jobs; refused when one of them has begun to publish.
fn stands(http: &mut dyn Http, on: &Target<'_>, id: u64, now: i64) -> Result<Standing, NotForced> {
    let jobs = match Client::new(http, on.server, on.repo, on.token).raw_jobs(id, None) {
        Ok(Some(jobs)) => jobs,
        Ok(None) => return Ok(Standing::Unknown("the server doesn't have its jobs any more".into())),
        Err(why) => return Ok(Standing::Unknown(format!("its jobs could not be read: {why}"))),
    };
    let begun = |j: &JobTimes| is_publish_job(&j.name) && j.started.is_some() && now == 0;
    if jobs.iter().map(JobTimes::from_json).any(|j| begun(&j)) {
        return Err(NotForced::Refused(
            "it has begun to publish, so it isn't ended by force: the release may be out, and the run would read as cancelled. Look at the release's page. If only \"run page\" is missing, leave the run alone: it holds no dispatch, and the server ends it by itself within about 30 hours".into(),
        ));
    }
    Ok(forgotten(&jobs, now))
}

/// Cancels run `id` of `repo` on `server`: one read of that run and, when it still runs, one post to its own cancel URL.
pub fn cancel_run(http: &mut dyn Http, server: &str, repo: &str, token: &str, id: u64) -> Result<Cancelled, String> {
    let api = format!("{}/api/v1/repos/{repo}/actions", server.trim_end_matches('/'));
    let run = http.get_json(&format!("{api}/runs/{id}"), token)?;
    let url = own_cancel_url(&run, &api, id)?;
    if let Some(conclusion) = end_of(&run) {
        return Ok(Cancelled::AlreadyFinished { run: id, conclusion });
    }
    http.post_json(&url, token, &serde_json::json!({}))?;
    Ok(Cancelled::Sent { run: id })
}

#[cfg(test)]
#[path = "cancel/force_tests.rs"]
mod force_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const API: &str = "https://gitea.invalid/api/v1/repos/example/paddock/actions";

    #[derive(Default)]
    struct Stub {
        run: Value,
        gets: Vec<String>,
        posts: Vec<String>,
    }

    impl Http for Stub {
        fn get_json(&mut self, url: &str, _token: &str) -> Result<Value, String> {
            self.gets.push(url.to_string());
            Ok(self.run.clone())
        }
        fn post_json(&mut self, url: &str, _token: &str, _body: &Value) -> Result<Value, String> {
            self.posts.push(url.to_string());
            Ok(Value::Null)
        }
    }

    fn run(id: u64, status: &str, cancel_url: &str) -> Value {
        json!({"id": id, "status": status, "cancel_url": cancel_url})
    }

    /// Only the handle's own run is read and only its own cancel URL is posted to: no run list, never "the newest".
    #[test]
    fn it_posts_to_the_cancel_url_of_that_run_only() {
        let mut http = Stub {
            run: run(9071, "in_progress", &format!("{API}/runs/9071/cancel")),
            ..Stub::default()
        };
        let got = cancel_run(&mut http, "https://gitea.invalid", "example/paddock", "t", 9071).expect("sent");
        assert_eq!(got, Cancelled::Sent { run: 9071 });
        assert_eq!(http.gets, [format!("{API}/runs/9071")], "one read, of that run");
        assert_eq!(http.posts, [format!("{API}/runs/9071/cancel")], "one post, to its own cancel_url");
        assert!(got.line().contains("never a pass"), "{}", got.line());
    }

    /// Foreign text is data (ER-54): a cancel_url for another run, or another host, is refused and nothing is posted.
    #[test]
    fn a_cancel_url_that_is_not_the_runs_own_is_refused_and_nothing_is_sent() {
        for bad in [
            format!("{API}/runs/9072/cancel"),
            "https://evil.invalid/api/v1/repos/example/paddock/actions/runs/9071/cancel".to_string(),
            format!("{API}/runs/9071/delete"),
        ] {
            let mut http = Stub {
                run: run(9071, "queued", &bad),
                ..Stub::default()
            };
            let e = cancel_run(&mut http, "https://gitea.invalid", "example/paddock", "t", 9071).expect_err(&bad);
            assert!(e.contains("nothing was sent"), "{e}");
            assert!(http.posts.is_empty(), "{bad}");
        }
        let mut http = Stub {
            run: run(5, "queued", &format!("{API}/runs/9071/cancel")),
            ..Stub::default()
        };
        assert!(cancel_run(&mut http, "https://gitea.invalid", "example/paddock", "t", 9071).is_err());
        assert!(http.posts.is_empty(), "a server answer for another run id");
    }

    #[test]
    fn a_finished_run_gets_no_post() {
        for (status, conclusion, said) in [
            ("completed", json!("success"), "(it is green)"),
            ("completed", json!("failure"), "(it failed)"),
            ("completed", json!("cancelled"), "(it was cancelled)"),
            ("completed", json!("skipped"), "(it ended as \"skipped\")"),
            ("completed", Value::Null, "(how it ended is not known)"),
            ("success", Value::Null, "(it is green)"),
            ("failure", json!(""), "(it failed)"),
        ] {
            let mut http = Stub {
                run: run(9071, status, &format!("{API}/runs/9071/cancel")),
                ..Stub::default()
            };
            http.run["conclusion"] = conclusion;
            let got = cancel_run(&mut http, "https://gitea.invalid", "example/paddock", "t", 9071).expect("read");
            assert!(matches!(got, Cancelled::AlreadyFinished { .. }), "{status}");
            assert!(got.line().contains(said), "{}", got.line());
            assert!(http.posts.is_empty(), "{status}");
        }
    }

    /// The read-only triage and the cancel command are apart: nothing in the triage module posts (its own test asserts the URLs it asks).
    #[test]
    fn a_run_that_cannot_be_read_is_an_error_and_nothing_is_posted() {
        struct Down;
        impl Http for Down {
            fn get_json(&mut self, _: &str, _: &str) -> Result<Value, String> {
                Err("HTTP 502".into())
            }
        }
        assert_eq!(
            cancel_run(&mut Down, "https://gitea.invalid", "example/paddock", "t", 1),
            Err("HTTP 502".into())
        );
    }
}

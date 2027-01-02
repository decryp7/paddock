// ci-runs-reader: the fake Gitea of the tests
//! A scripted [`Http`] for the tests: replies by URL, records every request.

use crate::http::Http;
use serde_json::Value;
use std::collections::HashMap;

/// Recorded replies: JSON by URL, job logs by job id, and job logs that fail.
#[derive(Default)]
pub struct Fake {
    json: HashMap<String, Value>,
    logs: HashMap<u64, Result<String, String>>,
    urls: Vec<String>,
    errors: HashMap<String, String>,
    bytes: HashMap<String, Vec<u8>>,
    posts: Vec<String>,
    artifacts: HashMap<String, Vec<Value>>,
}

impl Fake {
    /// The replies recorded in a folder: `runs-1.json` (page 1 of the run list), `run-<id>.json` (one run), `jobs-<run>.json` (every job of a run) and
    /// `log-<job>.txt`, `runners.json` (the server's runners), `attempt-<run>-<n>.json` (the jobs of an earlier attempt) and `commit-<sha>.json` (a commit's parents), for `repo` on
    /// `https://gitea.invalid`. Anything else is a 404.
    pub fn from_dir(dir: &std::path::Path, repo: &str) -> Fake {
        let api = format!("https://gitea.invalid/api/v1/repos/{repo}/actions");
        let mut f = Fake::default();
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        for n in names {
            let path = dir.join(&n);
            if n == "runs-1.json" {
                f.json(
                    &format!("{api}/runs?limit=50&page=1"),
                    serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap(),
                );
            } else if let Some(id) = n.strip_prefix("run-").and_then(|r| r.strip_suffix(".json")) {
                f.json(
                    &format!("{api}/runs/{id}"),
                    serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap(),
                );
            } else if let Some(id) = n.strip_prefix("jobs-").and_then(|r| r.strip_suffix(".json")) {
                f.jobs(
                    &format!("{api}/runs/{id}"),
                    &serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap(),
                );
            } else if let Some((run, attempt)) = n
                .strip_prefix("attempt-")
                .and_then(|r| r.strip_suffix(".json"))
                .and_then(|r| r.split_once('-'))
            {
                f.jobs(
                    &format!("{api}/runs/{run}/attempts/{attempt}"),
                    &serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap(),
                );
            } else if let Some(sha) = n.strip_prefix("commit-").and_then(|r| r.strip_suffix(".json")) {
                f.json(
                    &format!("https://gitea.invalid/api/v1/repos/{repo}/git/commits/{sha}"),
                    serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap(),
                );
            } else if let Some(id) = n.strip_prefix("artifacts-").and_then(|r| r.strip_suffix(".json")) {
                // What the recording holds is the whole list of its server: the older ones have the first 30 of up to 57.
                let body: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                for a in body["artifacts"].as_array().unwrap() {
                    f.artifact(&format!("{api}/runs/{id}"), a.clone());
                }
            } else if let Some(id) = n.strip_prefix("artifact-").and_then(|r| r.strip_suffix(".zip.hex")) {
                let zip = crate::ci_runs::record::unhex(&std::fs::read_to_string(&path).unwrap()).unwrap();
                f.bytes.insert(format!("{api}/artifacts/{id}/zip"), zip);
            } else if n == "runners.json" {
                // The server's runners (`GET /api/v1/admin/actions/runners`), for a shape that has a runner go away.
                f.json(
                    "https://gitea.invalid/api/v1/admin/actions/runners?limit=50&page=1",
                    serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap(),
                );
            } else if let Some(id) = n.strip_prefix("log-").and_then(|r| r.strip_suffix(".txt")) {
                f.log(id.parse().unwrap(), &std::fs::read_to_string(&path).unwrap());
            }
        }
        f
    }

    /// The job list of `run` says from now on that it holds one more job than it shows.
    pub fn cut_jobs(&mut self, run: u64) {
        let of = format!("/runs/{run}/jobs?");
        let mut cut = 0;
        for (_, body) in self.json.iter_mut().filter(|(url, _)| url.contains(&of)) {
            body["total_count"] = (body["total_count"].as_u64().unwrap() + 1).into();
            cut += 1;
        }
        assert!(cut > 0, "run {run} has a job list to cut");
    }

    /// Answer the job list below `of` with the recorded one, in pages as the server gives it.
    fn jobs(&mut self, of: &str, body: &Value) {
        let jobs = body["jobs"].as_array().unwrap();
        for page in 0..jobs.len().div_ceil(50).max(1) {
            let part: Vec<&Value> = jobs.iter().skip(page * 50).take(50).collect();
            self.json(
                &format!("{of}/jobs?limit=50&page={}", page + 1),
                serde_json::json!({"total_count": body["total_count"], "jobs": part}),
            );
        }
    }

    /// The run at `of` (`<api>/runs/<id>`) has sent `artifact` too.
    pub fn artifact(&mut self, of: &str, artifact: Value) {
        self.artifacts.entry(of.to_string()).or_default().push(artifact);
    }

    /// The server's answer to a question for the artifacts of a run, by name or for all, in pages. One that sent none has an empty list.
    fn artifact_page(&self, url: &str) -> Option<Value> {
        let (of, query) = url.split_once("/artifacts?")?;
        let value = |key: &str| query.split('&').find_map(|p| p.strip_prefix(key)?.strip_prefix('='));
        let (limit, page): (usize, usize) = (value("limit")?.parse().ok()?, value("page")?.parse().ok()?);
        let all = self.artifacts.get(of).into_iter().flatten();
        let named: Vec<&Value> = all.filter(|a| value("name").is_none_or(|n| a["name"] == n)).collect();
        let part: Vec<&&Value> = named.iter().skip((page - 1) * limit).take(limit).collect();
        Some(serde_json::json!({"total_count": named.len(), "artifacts": part}))
    }

    /// The run at `of` (`<api>/runs/<id>`), whose jobs are there on one page, has the job that makes its page too, and it ended with `conclusion`.
    /// The answer is how the server then calls the whole run. Both are recorded: runs 13742 (made), 13784 (the limit of its step ran out) and
    /// 13778 (the limit of the job).
    pub fn page_job(&mut self, of: &str, conclusion: &str) -> String {
        let recorded: Value = serde_json::from_str(include_str!("../../tests/ci-runs/run-page-ended.json")).unwrap();
        let ended = |r: &&Value| r["jobs"].as_array().unwrap().last().unwrap()["conclusion"] == conclusion;
        let run = recorded.as_array().unwrap().iter().find(ended).expect("a recorded end");
        let page = self.json.get_mut(&format!("{of}/jobs?limit=50&page=1")).expect("the run has jobs");
        let jobs = page["jobs"].as_array_mut().unwrap();
        jobs.extend(run["jobs"].as_array().unwrap().iter().cloned());
        page["total_count"] = jobs.len().into();
        run["conclusion"].as_str().unwrap().to_string()
    }

    /// Answer `url` with `body`.
    pub fn json(&mut self, url: &str, body: Value) {
        self.json.insert(url.to_string(), body);
    }

    /// The same server with `body` at `url`.
    pub fn with(mut self, url: &str, body: Value) -> Fake {
        self.json(url, body);
        self
    }

    /// Answer the raw file at `url` with `text`.
    pub fn file(&mut self, url: &str, text: &str) {
        self.json.insert(url.to_string(), Value::String(text.to_string()));
    }

    /// Answer a download of `url` with `bytes` (an artifact's zip).
    pub fn zip(&mut self, url: &str, bytes: Vec<u8>) {
        self.bytes.insert(url.to_string(), bytes);
    }

    /// Fail `url` with `error` (a server error, not a 404).
    pub fn error(&mut self, url: &str, error: &str) {
        self.errors.insert(url.to_string(), error.to_string());
    }

    /// Forget the reply for `url` (it becomes a 404).
    pub fn remove_json(&mut self, url: &str) {
        self.json.remove(url);
    }

    /// Answer the log of `job` with `text`.
    pub fn log(&mut self, job: u64, text: &str) {
        self.logs.insert(job, Ok(text.to_string()));
    }

    /// Forget the log of `job` (the server has none: a 404).
    pub fn forget_log(&mut self, job: u64) {
        self.logs.remove(&job);
    }

    /// Fail the log of `job` with `error`.
    pub fn fail(&mut self, job: u64, error: &str) {
        self.logs.insert(job, Err(error.to_string()));
    }

    /// The runs of page 1 of the run list.
    pub fn take_runs(&self) -> Vec<Value> {
        let page = &self.json[&self.runs_url()];
        page["workflow_runs"].as_array().cloned().unwrap_or_default()
    }

    /// Replace the runs of page 1 of the run list.
    pub fn set_runs(&mut self, runs: Vec<Value>) {
        let url = self.runs_url();
        self.json
            .insert(url, serde_json::json!({"total_count": runs.len(), "workflow_runs": runs}));
    }

    fn runs_url(&self) -> String {
        self.json
            .keys()
            .find(|u| u.ends_with("/runs?limit=50&page=1"))
            .cloned()
            .unwrap_or_default()
    }

    /// Every URL asked for, in order.
    pub fn requested(&self) -> &[String] {
        &self.urls
    }

    /// Every URL posted to, in order (a write is recorded and answers empty).
    pub fn posted(&self) -> &[String] {
        &self.posts
    }
}

/// A zip with one entry as a server's download holds it: stored (method 0) or deflated (8). The reader does not check the CRC.
pub fn zip_of(name: &str, data: &[u8], deflate: bool) -> Vec<u8> {
    zip_of_all(&[(name, data)], deflate)
}

/// [`zip_of`] with several entries.
pub fn zip_of_all(entries: &[(&str, &[u8])], deflate: bool) -> Vec<u8> {
    let (mut z, mut central) = (Vec::new(), Vec::new());
    for (name, data) in entries {
        let (method, body) = if deflate {
            (8u16, miniz_oxide::deflate::compress_to_vec(data, 6))
        } else {
            (0u16, data.to_vec())
        };
        let local = z.len() as u32;
        // From the method on, both headers hold the same: method, time, CRC, the two sizes and the name's length.
        let mut same = method.to_le_bytes().to_vec();
        same.extend([0u8; 8]);
        same.extend((body.len() as u32).to_le_bytes());
        same.extend((data.len() as u32).to_le_bytes());
        same.extend((name.len() as u16).to_le_bytes());
        z.extend(0x0403_4b50u32.to_le_bytes());
        z.extend([20, 0, 0, 0]);
        z.extend(&same);
        z.extend(0u16.to_le_bytes());
        z.extend(name.as_bytes());
        z.extend(&body);
        central.extend(0x0201_4b50u32.to_le_bytes());
        central.extend([20, 0, 20, 0, 0, 0]);
        central.extend(&same);
        central.extend([0u8; 12]);
        central.extend(local.to_le_bytes());
        central.extend(name.as_bytes());
    }
    let (cd, n) = (z.len() as u32, entries.len() as u16);
    z.extend(&central);
    z.extend(0x0605_4b50u32.to_le_bytes());
    z.extend([0u8; 4]);
    z.extend(n.to_le_bytes());
    z.extend(n.to_le_bytes());
    z.extend((central.len() as u32).to_le_bytes());
    z.extend(cd.to_le_bytes());
    z.extend(0u16.to_le_bytes());
    z
}

/// Serves `record` as the artifact of its run (id `id`) under `api` (`https://gitea.invalid/api/v1/repos/<repo>/actions`).
pub fn serve_record(f: &mut Fake, api: &str, id: u64, record: &crate::ci_runs::job_record::JobRecord) {
    use crate::ci_runs::job_record::{RECORD_FILE, artifact_name};
    let name = artifact_name(&record.job, record.attempt);
    f.artifact(
        &format!("{api}/runs/{}", record.run),
        serde_json::json!({"id": id, "name": name, "expired": false}),
    );
    f.zip(
        &format!("{api}/artifacts/{id}/zip"),
        zip_of(RECORD_FILE, serde_json::to_string(&record.to_json()).unwrap().as_bytes(), true),
    );
}

/// Serves `text` as the `results.jsonl` artifact of job `job` in attempt 1 of `run` (id `id`) under `api`.
pub fn serve_results(f: &mut Fake, api: &str, run: u64, job: &str, id: u64, text: &str) {
    use crate::ci_runs::results::{RESULTS_FILE, artifact_name};
    let name = artifact_name(job, 1);
    f.artifact(
        &format!("{api}/runs/{run}"),
        serde_json::json!({"id": id, "name": name, "expired": false}),
    );
    f.zip(&format!("{api}/artifacts/{id}/zip"), zip_of(RESULTS_FILE, text.as_bytes(), true));
}

impl Http for Fake {
    fn get_json(&mut self, url: &str, token: &str) -> Result<Value, String> {
        assert!(!token.is_empty(), "the client must send its token");
        self.urls.push(url.to_string());
        if let Some(e) = self.errors.get(url) {
            return Err(e.clone());
        }
        // As the server does: a list of runs with nothing in it is an empty list, not a 404 ([`Fake::error`] gives one).
        let none = url
            .contains("/actions/runs?")
            .then(|| serde_json::json!({"total_count": 0, "workflow_runs": []}));
        self.json
            .get(url)
            .cloned()
            .or(none)
            .or_else(|| self.artifact_page(url))
            .ok_or_else(|| format!("curl exited with 22: The requested URL returned error: 404 ({url})"))
    }

    fn send_json(&mut self, method: &str, url: &str, token: &str, _body: Option<&Value>) -> Result<Value, String> {
        assert!(!token.is_empty(), "the client must send its token");
        self.posts.push(format!("{method} {url}"));
        Ok(Value::Null)
    }

    fn get_bytes(&mut self, url: &str, token: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
        assert!(!token.is_empty(), "the client must send its token");
        self.urls.push(url.to_string());
        let b = self
            .bytes
            .get(url)
            .ok_or_else(|| format!("curl exited with 22: The requested URL returned error: 404 ({url})"))?;
        assert!(b.len() as u64 <= max_bytes, "the client bounds an artifact download");
        Ok(b.clone())
    }

    fn get_from(&mut self, url: &str, token: &str, from: u64) -> Result<Vec<u8>, String> {
        let text = self.get_text(url, token)?;
        let rest = usize::try_from(from).ok().and_then(|from| text.as_bytes().get(from..));
        rest.map(<[u8]>::to_vec)
            .ok_or_else(|| format!("curl exited with 22: The requested URL returned error: 416 ({url})"))
    }

    fn get_text(&mut self, url: &str, _token: &str) -> Result<String, String> {
        self.urls.push(url.to_string());
        // A raw file: its text, recorded as a JSON string.
        if let Some(text) = self.json.get(url).and_then(Value::as_str) {
            return Ok(text.to_string());
        }
        let id: u64 = url
            .split("/jobs/")
            .nth(1)
            .and_then(|r| r.split('/').next())
            .and_then(|n| n.parse().ok())
            .unwrap_or(0);
        self.logs
            .get(&id)
            .cloned()
            .unwrap_or_else(|| Err(format!("curl exited with 22: The requested URL returned error: 404 ({url})")))
    }
}

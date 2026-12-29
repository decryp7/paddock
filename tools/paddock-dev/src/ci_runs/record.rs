// ci-runs-reader: ci record-fixture: records finished runs as test fixtures
//! `ci record-fixture <run>...`: records finished runs of the Gitea Actions API as test fixtures, scrubbed on capture.
//!
//! A recording is kept in git for good, and the API's answers carry people and machines: full names, e-mail addresses, avatar
//! links, logins and runner host names. [`scrub`] replaces them with invented values before anything is written, and conformance
//! C110 fails any fixture that still holds one. The recorder writes, per run, `run-<id>.json`, `jobs-<id>.json` (every
//! job) and `log-<job>.txt` for each job that ran (only the lines the readers need, see [`trim_log`]: the plan job's scope line, the
//! nextest and Playwright result lines), `attempt-<run>-<n>.json` for each earlier attempt of a rerun run, `commit-<sha>.json` (the
//! parents only) for the head of a `trial/` run, and one `runs-1.json` listing the recorded runs, which is the layout of
//! [`Fake::from_dir`](super::testutil::Fake::from_dir). `--name <shape>` records into `tests/fixtures/runs/<shape>/`, the shapes the
//! replay suite reads (`ci_runs::replay`, docs/testing/ci-replay.md). Read-only on the server.

use super::client::Client;
use crate::http::Http;
use crate::job_outcome::JobOutcome;
use crate::log_text::plain;
use crate::wait::CurlHttp;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// The server name every recording carries instead of the real one.
pub const PLACEHOLDER_HOST: &str = "gitea.invalid";
/// The account and owner name a recording carries.
pub const PLACEHOLDER_OWNER: &str = "example";

/// Arguments of `ci record-fixture`.
#[derive(clap::Args)]
pub struct RecordArgs {
    /// The finished runs to record (ids from the runs' URLs).
    #[arg(required = true)]
    runs: Vec<u64>,
    /// The folder the files are written to (create it under the test folder of the tool that reads them).
    #[arg(long, conflicts_with = "name", required_unless_present = "name")]
    out: Option<PathBuf>,
    /// Record a replay shape: the files go to `tools/paddock-dev/tests/fixtures/runs/<name>/` (docs/testing/ci-replay.md).
    #[arg(long)]
    name: Option<String>,
    /// The repository.
    #[arg(long, default_value = crate::ci_server::REPO)]
    repo: String,
    /// The Gitea server.
    #[arg(long, default_value = super::SERVER)]
    server: String,
}

/// Replaces the identities in an API answer with invented values, in place. `runners` keeps one `runner-N` per real runner name
/// across the answers of one recording, so a recording still tells two runners apart.
pub fn scrub(v: &mut Value, real_host: &str, real_owner: &str, runners: &mut BTreeMap<String, usize>) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(|x| scrub(x, real_host, real_owner, runners)),
        Value::Object(o) => {
            for (k, x) in o.iter_mut() {
                if let Value::String(s) = x {
                    if let Some(n) = identity(k, s, runners) {
                        *s = n;
                        continue;
                    }
                    *s = rename(s, real_host, real_owner);
                } else {
                    scrub(x, real_host, real_owner, runners);
                }
            }
        }
        _ => {}
    }
}

fn rename(s: &str, real_host: &str, real_owner: &str) -> String {
    let mut out = s.to_string();
    if !real_host.is_empty() {
        out = out.replace(real_host, PLACEHOLDER_HOST);
    }
    if !real_owner.is_empty() {
        out = out.replace(real_owner, PLACEHOLDER_OWNER);
    }
    // A person's own site (the owner's website field) is not the server's name.
    if let Some(i) = out.find("://").map(|i| i + 3) {
        let rest = &out[i..];
        if rest.ends_with(".net") && !rest.contains('/') && !rest.starts_with(PLACEHOLDER_HOST) {
            out = format!("{}{PLACEHOLDER_HOST}", &out[..i]);
        }
    }
    out
}

/// The placeholder for the value of an identity key, or `None` when the key holds no identity.
fn identity(key: &str, value: &str, runners: &mut BTreeMap<String, usize>) -> Option<String> {
    Some(match key {
        // A repository's `full_name` is `owner/name`; a person's is a name.
        "full_name" if value.contains('/') => format!("{PLACEHOLDER_OWNER}/{}", value.rsplit('/').next().unwrap_or("repo")),
        "full_name" => "Example User".into(),
        "email" => "user@example.com".into(),
        "avatar_url" if value.is_empty() => String::new(),
        "avatar_url" => format!("https://{PLACEHOLDER_HOST}/avatar.png"),
        "login" | "username" => "user".into(),
        "login_name" | "location" => String::new(),
        "website" if value.is_empty() => String::new(),
        "website" => format!("https://{PLACEHOLDER_HOST}"),
        "hostname" | "runner_name" if value.is_empty() || value == "undefined" => value.to_string(),
        "hostname" | "runner_name" => {
            let next = runners.len() + 1;
            format!("runner-{}", runners.entry(value.to_string()).or_insert(next))
        }
        _ => return None,
    })
}

/// Every URL's host in `line` that is not already a placeholder (`*.invalid`, `example.*`, `localhost`) becomes [`PLACEHOLDER_HOST`]: a
/// recorded log names no real host, a documentation link included (conformance C110 reads the recorded logs for it).
fn placeholder_url_hosts(line: &str) -> String {
    use std::sync::OnceLock;
    static URL: OnceLock<Option<regex::Regex>> = OnceLock::new();
    let Some(re) = URL
        .get_or_init(|| regex::Regex::new(r"\b([a-z][a-z0-9+.-]*://(?:[^\s/@]*@)?)([A-Za-z0-9._-]+)").ok())
        .as_ref()
    else {
        return line.to_string();
    };
    re.replace_all(line, |c: &regex::Captures| {
        let host = c[2].to_ascii_lowercase();
        let placeholder = host == "localhost"
            || host.ends_with(".invalid")
            || host == "example"
            || host.starts_with("example.")
            || host.contains(".example.");
        format!("{}{}", &c[1], if placeholder { &c[2] } else { PLACEHOLDER_HOST })
    })
    .into_owned()
}

/// Whether the line `at` of `lines` is an error that a compiler gives with its place, that place, or what stands between the two
/// ([`super::step_log::placed_error`]).
fn of_placed_error(lines: &[&str], at: usize) -> bool {
    let lines: Vec<String> = lines.iter().map(|l| plain(l)).collect();
    // per-item: three starts at most, in memory
    (0..=at).any(|from| {
        let three = &lines[from..lines.len().min(from + 3)];
        let starts = three.first().is_some_and(|l| l.trim_start().starts_with("error"));
        let place = three.iter().position(|l| l.trim_start().starts_with("--> "));
        starts && super::step_log::placed_error(three).is_some() && place.is_some_and(|p| at <= from + p)
    })
}

/// The lines at which a job goes over to other work, for the times of a run's page: groups, what `./dev` says of its waits and builds, a build.
const WORK: &str = r"^(::group::|nextest-args: |dev: (another run is|waited|waiting,|built) |(::warning::)?run: .+ (waits for room: |waited \d+ s for room|no room after ))";

/// The lines of a job log that the nextest reader needs (`Job:` key, `Starting`, a test's end, `Summary`, errors, the line before a runner exit line), and the
/// stress reader of `ci run-test` ([`super::run_test::read_stress`]: a test's pass in a stress iteration, `PASS [..] [i/N]`, and a panic with its
/// message, the next line that is not empty), and the lines that say what the job did when ([`WORK`]), scrubbed as the
/// API answers are: the server and owner names ([`rename`]), runner and disk names, and the user folder of a home path.
pub fn trim_log(log: &str, real_host: &str, real_owner: &str) -> String {
    let keep = regex::Regex::new(&format!(
        r"^\s*(Job: |plan (scope|verdict): |Starting \d+ tests?|(FAIL|TIMEOUT|TMT|SIG\w*|FLAKY|FLKY\S*|TRY \d+ (FAIL|TIMEOUT|PASS|SIG\w*))\b|(PASS|LEAK)\s+\[[^\]]*\]\s+{iteration}|repeat error: |.*\bpanicked at |Summary \[|Stress test \[|.*tests? (were |was )?not run|Cancelling due to|##\[error\]|::error::|error\[E\d+\]: |(Success|Failure|Skipped|Cancelled) - |Cleaning up container for job|Job (succeeded|failed))",
        iteration = crate::nextest_log::ITERATION
    ));
    // conformance: dropped-error — the pattern is fixed, and the tests of this function are red when it is none
    let Ok(keep) = keep else { return String::new() };
    // These patterns are fixed too.
    let (Ok(work), Ok(tests)) = (regex::Regex::new(WORK), regex::Regex::new(r"^\s+Starting \d+ tests?")) else {
        return String::new();
    };
    // Whether a line of this build is kept already: a build prints hundreds, and the first one says when it began.
    let mut builds = false;
    // (pattern, replacement), in order. Runner work folders name the runner and the disk: `/Volumes/<disk>/gitea-runners/<runner>`;
    // any other folder on a named disk (the CI home `/Volumes/<disk>/ci/home/...`) names the disk too. Home folders name the user:
    // `/Users/<name>` (macOS), `/home/<name>` (Linux), `C:\Users\<name>` and `C:/Users/<name>` (Windows, also JSON-escaped). A
    // name ends at a separator, white space or a quote.
    const NAME: &str = r#"[^/\\\s'`"]+"#;
    let rules: Vec<(regex::Regex, &str)> = [
        (
            format!("/Volumes/{NAME}/gitea-runners/{NAME}"),
            "/Volumes/disk/gitea-runners/runner-1",
        ),
        (format!("/Volumes/{NAME}"), "/Volumes/disk"),
        // A home folder starts a path: `app/home/user-card.spec.ts` is a repository path whose scrubbed name would stop the vitest reader
        // from matching it again (the recording of a log must equal the trim of itself).
        (format!("(^|[^A-Za-z0-9_./-])/Users/{NAME}"), "${1}/Users/user"),
        (format!("(^|[^A-Za-z0-9_./-])/home/{NAME}"), "${1}/home/user"),
        (
            format!(r"(?i)([A-Z]:)(\\{{1,2}}|/)Users(\\{{1,2}}|/){NAME}"),
            "${1}${2}Users${3}user",
        ),
    ]
    .into_iter()
    .filter_map(|(p, r)| regex::Regex::new(&p).ok().map(|re| (re, r)))
    .collect();
    if rules.len() != 5 {
        return String::new();
    }
    let mut out = String::new();
    let lines: Vec<&str> = log.lines().collect();
    for (i, l) in lines.iter().enumerate() {
        // The line before the runner's exit line is what the failed command printed last (`advisories FAILED, ...`): the step's error
        // when it prints no annotation (ci_runs::step_log, run 9969).
        let before_exit = lines
            .get(i + 1)
            .is_some_and(|n| plain(n).starts_with("##[error]Process completed with exit code "));
        // A panic's message is the next line that is not empty after its `panicked at` line (ci run-test's first error of a failure).
        let after_panic = lines[..i]
            .iter()
            .rev()
            .find(|p| !plain(p).trim().is_empty())
            .is_some_and(|p| plain(p).contains("panicked at "))
            && !plain(l).trim().is_empty();
        let line = plain(l);
        let turns = work.is_match(&line);
        if turns || tests.is_match(&line) {
            builds = false;
        }
        let begins_build = !builds && line.trim_start().starts_with("Compiling ") && line.starts_with(' ');
        builds |= begins_build;
        if before_exit
            || after_panic
            || turns
            || begins_build
            || keep.is_match(&plain(l))
            || crate::nextest_log::is_problem_line(&plain(l))
            || crate::ci_runs::logfind::reads(&plain(l))
            || crate::ci_runs::step::looks::reads(&plain(l))
            || of_placed_error(&lines[i.saturating_sub(2)..lines.len().min(i + 3)], i.min(2))
            || crate::ci_runs::infra::reads_checkout_lost(&plain(l))
        {
            let mut l = rename(l, real_host, real_owner);
            for (re, with) in &rules {
                l = re.replace_all(&l, *with).into_owned();
            }
            let l = placeholder_url_hosts(&l);
            out.push_str(&l);
            out.push('\n');
        }
    }
    out
}

/// Every job of an attempt of run `id` (`None`: the last one) in one answer, however many pages the server gives it in; the stand-in server of
/// the replays serves it in pages again.
fn job_list(http: &mut dyn Http, server: &str, repo: &str, token: &str, id: u64, attempt: Option<u64>) -> Result<Value, String> {
    let jobs = Client::new(http, server, repo, token)
        .raw_jobs(id, attempt)?
        .ok_or_else(|| format!("the server has no job list for run {id}"))?;
    Ok(serde_json::json!({"total_count": jobs.len(), "jobs": jobs}))
}

/// What a recording of runs holds, ready to write: file name and content.
pub fn record(
    http: &mut dyn Http,
    server: &str,
    repo: &str,
    token: &str,
    runs: &[u64],
    log: &mut dyn FnMut(&str),
) -> Result<Vec<(String, String)>, String> {
    let api = format!("{}/api/v1/repos/{repo}/actions", server.trim_end_matches('/'));
    let host = server
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/');
    let owner = repo.split('/').next().unwrap_or("");
    let mut runners = BTreeMap::new();
    let mut files = Vec::new();
    let mut run_objects = Vec::new();
    for id in runs {
        let mut run = http.get_json(&format!("{api}/runs/{id}"), token)?;
        let mut jobs = job_list(http, server, repo, token, *id, None)?;
        let logged: Vec<u64> = jobs["jobs"]
            .as_array()
            .map(|a| {
                a.iter()
                    // Record the log of every job that ran (the readers grade a pass by its log too, and the plan job's holds the
                    // scope line): a skip has no log.
                    .filter(|j| !matches!(JobOutcome::from_api(j["conclusion"].as_str().unwrap_or("")), JobOutcome::Skipped))
                    .filter_map(|j| j["id"].as_u64())
                    .collect()
            })
            .unwrap_or_default();
        // per-item: the server has no bulk log call; each trimmed log is a few lines, and a recording is made once per shape.
        for job in logged {
            match http.get_text(&format!("{api}/jobs/{job}/logs"), token) {
                Ok(t) => files.push((format!("log-{job}.txt"), trim_log(&t, host, owner))),
                Err(e) => log(&format!("::warning::job {job}: its log was not recorded ({e})")),
            }
        }
        // The jobs of each earlier attempt of a rerun (the verdict reads them to see a green that rests on a retry).
        let attempts = run["run_attempt"].as_u64().unwrap_or(1);
        for n in 1..attempts {
            // per-item: one list per earlier attempt; a rerun has one or two.
            let mut earlier = job_list(http, server, repo, token, *id, Some(n))?;
            // The log of each failed job of that attempt: the verdict reads it to tell a lost report from a failure (user decision 137).
            let failed: Vec<u64> = earlier["jobs"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter(|j| matches!(JobOutcome::from_api(j["conclusion"].as_str().unwrap_or("")), JobOutcome::Failed))
                        .filter_map(|j| j["id"].as_u64())
                        .collect()
                })
                .unwrap_or_default();
            // per-item: the server has no bulk log call; an attempt has one or two failed jobs, a recording is made once per shape.
            for job in failed {
                match http.get_text(&format!("{api}/jobs/{job}/logs"), token) {
                    Ok(t) => files.push((format!("log-{job}.txt"), trim_log(&t, host, owner))),
                    Err(e) => log(&format!("::warning::job {job} (attempt {n}): its log was not recorded ({e})")),
                }
            }
            scrub(&mut earlier, host, owner, &mut runners);
            files.push((format!("attempt-{id}-{n}.json"), format!("{earlier:#}\n")));
        }
        // A trial's merge commit: only its parents are read (the member is the second), so only they are kept.
        if run["head_branch"].as_str().is_some_and(|b| b.starts_with("trial/"))
            && let Some(sha) = run["head_sha"].as_str()
        {
            let commit = http.get_json(
                &format!("{}/git/commits/{sha}", api.strip_suffix("/actions").unwrap_or(&api)),
                token,
            )?;
            let parents: Vec<Value> = commit["parents"]
                .as_array()
                .map(|a| a.iter().map(|p| serde_json::json!({"sha": p["sha"]})).collect())
                .unwrap_or_default();
            files.push((
                format!("commit-{sha}.json"),
                format!("{:#}\n", serde_json::json!({"sha": sha, "parents": parents})),
            ));
        }
        // The run's artifacts (the `plan-record`): the whole list, each download's redirect and its zip
        // as hex. A run with none, or a server that cannot say, records none: this is no failure of the recording.
        let listed = Client::new(http, server, repo, token).raw_artifacts(*id);
        match listed.and_then(|l| l.ok_or_else(|| "the server has no list of them".into())) {
            Ok(list) => {
                let ids: Vec<(u64, bool)> = list
                    .iter()
                    .filter_map(|x| Some((x["id"].as_u64()?, x["expired"].as_bool().unwrap_or(false))))
                    .collect();
                let mut list = serde_json::json!({"total_count": list.len(), "artifacts": list});
                scrub(&mut list, host, owner, &mut runners);
                if !ids.is_empty() {
                    files.push((format!("artifacts-{id}.json"), format!("{list:#}\n")));
                }
                // per-item: the server has no bulk artifact call; a run has a few artifacts, and a recording is made once per shape.
                for (aid, _) in ids.into_iter().filter(|(_, expired)| !expired) {
                    let zip_url = format!("{api}/artifacts/{aid}/zip");
                    match http.get_redirect(&zip_url, token) {
                        Ok(Some(l)) => files.push((
                            format!("artifact-{aid}.redirect.txt"),
                            format!("{}\n", redirect_shape(&l, host, owner)),
                        )),
                        Ok(None) => files.push((format!("artifact-{aid}.redirect.txt"), "none\n".to_string())),
                        Err(e) => log(&format!("::warning::artifact {aid}: its redirect was not recorded ({e})")),
                    }
                    match http.get_bytes(&zip_url, token, 4 << 20) {
                        Ok(b) => files.push((format!("artifact-{aid}.zip.hex"), format!("{}\n", hex(&b)))),
                        Err(e) => log(&format!("::warning::artifact {aid}: its zip was not recorded ({e})")),
                    }
                }
            }
            Err(e) => log(&format!("::warning::run {id}: its artifacts were not recorded ({e})")),
        }
        scrub(&mut run, host, owner, &mut runners);
        scrub(&mut jobs, host, owner, &mut runners);
        log(&format!("run {id}: recorded"));
        files.push((format!("jobs-{id}.json"), format!("{jobs:#}\n")));
        files.push((format!("run-{id}.json"), format!("{run:#}\n")));
        run_objects.push(run);
    }
    run_objects.sort_by_key(|r| std::cmp::Reverse(r["id"].as_u64().unwrap_or(0)));
    let list = serde_json::json!({"total_count": run_objects.len(), "workflow_runs": run_objects});
    files.push(("runs-1.json".into(), format!("{list:#}\n")));
    Ok(files)
}

/// The path of a download's `Location`, with the host and owner renamed and the signature and expiry (a secret that lapses) dropped:
/// what the replay pins is where the server sends the download, not who signed it.
pub fn redirect_shape(location: &str, real_host: &str, real_owner: &str) -> String {
    rename(location.split_once('?').map_or(location, |(path, _)| path), real_host, real_owner)
}

/// Bytes as lower-case hex (a recording is text: a zip is kept as hex and read back by [`unhex`]).
pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The bytes of [`hex`]; `None` for anything else.
pub fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    (s.len().is_multiple_of(2) && s.is_ascii())
        .then(|| (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect())
        .flatten()
}

/// The folder of the replay suite's shapes, below the repository root.
pub const SHAPES: &str = "tools/paddock-dev/tests/fixtures/runs";

/// Whether `name` is a shape name: lower-case words joined by `-`, so it is one folder name and never a path.
pub fn valid_shape(name: &str) -> bool {
    !name.is_empty()
        && name
            .split('-')
            .all(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
}

/// The folder to write: `--out`, or the shape's folder below the repository root.
fn out_dir(a: &RecordArgs) -> Result<std::path::PathBuf, paddock_cli::CliError> {
    use paddock_cli::CliError;
    match (&a.out, &a.name) {
        (Some(out), None) => Ok(out.clone()),
        (None, Some(name)) if valid_shape(name) => {
            let here = std::env::current_dir().map_err(|e| CliError::failure(format!("The current folder cannot be read: {e}.")))?;
            let root = super::find_root(&here).ok_or_else(|| {
                CliError::failure("no repository root above the current folder.").with_hint("Run it inside the checkout.")
            })?;
            Ok(root.join(SHAPES).join(name))
        }
        (None, Some(name)) => Err(CliError::usage(format!("{name:?} is not a shape name."))
            .with_hint("Use lower-case words joined by `-`, for example green-train.")),
        _ => Err(CliError::usage("give exactly one of --name and --out.").with_hint("`--name <shape>` records a replay shape.")),
    }
}

/// `ci record-fixture`, against the real server.
pub fn command(a: &RecordArgs) -> Result<paddock_cli::Report, paddock_cli::CliError> {
    let out = out_dir(a)?;
    let token = super::token()?;
    let mut http = CurlHttp;
    let files = record(&mut http, &a.server, &a.repo, &token, &a.runs, &mut |l| crate::log_text::eline(l)).map_err(|e| {
        paddock_cli::CliError::failure(format!("the runs could not be recorded: {e}")).with_hint("Check the network and GITEA_TOKEN.")
    })?;
    std::fs::create_dir_all(&out).map_err(|e| paddock_cli::CliError::failure(format!("cannot create {}: {e}", out.display())))?;
    for (name, text) in &files {
        std::fs::write(out.join(name), text).map_err(|e| paddock_cli::CliError::failure(format!("cannot write {name}: {e}")))?;
    }
    let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
    Ok(paddock_cli::Report::new(
        serde_json::json!({"out": out.display().to_string(), "files": names}),
        format!("{} file(s) written to {}, identities scrubbed", files.len(), out.display()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ci_runs::testutil::Fake;
    use serde_json::json;

    /// The shape of the API's answer, with invented people.
    fn sample() -> Value {
        let person = |login: &str, name: &str| {
            json!({"login": login, "login_name": "", "full_name": name, "email": format!("1+{login}@noreply@real.example.net"),
                "avatar_url": "https://real.example.net/avatars/0123abcd", "website": "https://janedoe.net", "location": "Town", "html_url": format!("https://real.example.net/{login}"),
                "username": login, "last_login": "0001-01-01T00:00:00Z"})
        };
        json!({"id": 7, "path": "ci.yml@refs/heads/main", "actor": person("jdoe", "Jane Doe"), "trigger_actor": person("jdoe", "Jane Doe"),
            "repository": {"owner": person("jdoe", "Jane Doe"), "full_name": "jdoe/paddock", "name": "paddock",
                "clone_url": "https://real.example.net/jdoe/paddock.git", "avatar_url": ""},
            "jobs": [{"runner_name": "Gitea Action Runner (box-1)"}, {"runner_name": "Gitea Action Runner (box-2)"},
                {"runner_name": "Gitea Action Runner (box-1)"}, {"runner_name": ""}, {"runner_name": "undefined"}]})
    }

    /// ER-21 (the review of fix/checkout-lost-server found a full log pasted by hand into a fixture, with the real server in it; earlier
    /// fixtures were edited by hand too): every job log of every replay shape is what the recorder writes, so it equals the trim and the
    /// scrub of itself (both are idempotent). "A reader change records its real run" means the tool's own recording.
    #[test]
    fn every_replay_log_is_what_the_recorder_writes() {
        // The replay shapes (`tests/fixtures/runs/<shape>/`) and the recorded timings (`tests/ci-runs/**`).
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
        let mut folders = Vec::new();
        for shape in std::fs::read_dir(root.join("fixtures/runs")).unwrap() {
            folders.push(shape.unwrap().path());
        }
        // The invented timing logs of `tests/ci-runs` are not the recorder's output (hand-made): only their hosts are held to the rule.
        let invented = [root.join("ci-runs"), root.join("ci-runs/timings")];
        let mut off = Vec::new();
        let mut read = 0usize;
        for folder in invented {
            for f in std::fs::read_dir(&folder).unwrap() {
                let path = f.unwrap().path();
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                if name.ends_with(".txt") || name.ends_with(".log") {
                    read += 1;
                    let text = std::fs::read_to_string(&path).unwrap();
                    if placeholder_url_hosts(&text) != text {
                        off.push(format!(
                            "{} (names a real host)",
                            path.strip_prefix(env!("CARGO_MANIFEST_DIR")).unwrap().display()
                        ));
                    }
                }
            }
        }
        for folder in folders {
            for f in std::fs::read_dir(&folder).unwrap() {
                let path = f.unwrap().path();
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                if !(name.starts_with("log-") && name.ends_with(".txt")) {
                    continue;
                }
                read += 1;
                let text = std::fs::read_to_string(&path).unwrap();
                let again = trim_log(&text, "", "");
                if again != text {
                    let first = text.lines().zip(again.lines()).find(|(a, b)| a != b).map(|(a, b)| {
                        format!(
                            "{} -> {}",
                            a.chars().take(60).collect::<String>(),
                            b.chars().take(60).collect::<String>()
                        )
                    });
                    off.push(format!(
                        "{} (first line that differs: {first:?})",
                        path.strip_prefix(env!("CARGO_MANIFEST_DIR")).unwrap().display()
                    ));
                }
            }
        }
        // A reader that finds nothing proves nothing (ER-33): a moved folder or a changed name must not leave the class test empty.
        assert!(
            read >= 900,
            "only {read} replay logs were read (about 940 are recorded): did a folder move or a name change?"
        );
        assert!(
            off.is_empty(),
            "logs that are not the recorder's own output (re-record them with `./dev ci record-fixture`): {off:?}"
        );
    }

    /// Where a job goes over to other work: without these lines a page of the recorded run counts the time to the wrong work.
    #[test]
    fn a_trimmed_log_keeps_the_lines_at_which_the_work_changes() {
        let log = "2026-12-29T00:00:01.0Z ::group::cargo nextest run\n\
                   2026-12-29T00:00:02.0Z    Compiling one v1.0.0\n\
                   2026-12-29T00:00:03.0Z    Compiling two v1.0.0\n\
                   2026-12-29T00:00:04.0Z     Starting 3 tests across 1 binary\n\
                   2026-12-29T00:00:05.0Z    Compiling three v1.0.0\n";
        let kept = trim_log(log, "", "");
        for want in ["::group::cargo", "Compiling one", "Starting 3 tests", "Compiling three"] {
            assert!(kept.contains(want), "{want} is missing from {kept}");
        }
        assert!(!kept.contains("Compiling two"), "{kept}");
        assert_eq!(trim_log(&kept, "", ""), kept, "idempotent");
    }

    #[test]
    fn a_trimmed_log_keeps_what_the_playwright_and_vitest_readers_need() {
        // Run 10212's recording kept 843 bytes and lost the Playwright summary, so a replay saw a failure in "a step that is not a test".
        let log = "2026-12-12T08:20:00.0000000Z Job: app\n\
                   2026-12-12T08:21:00.0000000Z Running 226 tests using 1 worker\n\
                   2026-12-12T08:38:09.2223804Z   \u{2718}  138 [chromium] \u{203a} e2e/layout.spec.ts:271:7 \u{203a} wraps (6.1s)\n\
                   2026-12-12T08:42:14.5932318Z   1) [chromium] \u{203a} e2e/layout.spec.ts:271:7 \u{203a} wraps \u{2500}\u{2500}\n\
                   2026-12-12T08:42:14.5948232Z   1 flaky\n\
                   2026-12-12T08:42:14.5948397Z     [chromium] \u{203a} e2e/layout.spec.ts:271:7 \u{203a} wraps \u{2500}\u{2500}\u{2500}\n\
                   2026-12-12T08:42:14.5948494Z   224 passed (17.4m)\n\
                   2026-12-12T08:43:00.0000000Z  RUN  v5.0.5 /workspace/app\n\
                   2026-12-12T08:43:09.0000000Z  Test Files  1 failed | 3 passed (4)\n\
                   2026-12-12T08:43:10.0000000Z some other output line\n";
        let kept = trim_log(log, "dev.example", "owner");
        for want in [
            "Running 226 tests using",
            "  1 flaky",
            "e2e/layout.spec.ts:271:7 \u{203a} wraps \u{2500}\u{2500}\u{2500}",
            "224 passed",
            "RUN  v5.0.5",
            "Test Files  1 failed",
        ] {
            assert!(kept.contains(want), "{want:?} is missing from {kept:?}");
        }
        assert!(!kept.contains("some other output line"));
        // What the reader makes of the trimmed log is what it makes of the whole one.
        assert_eq!(crate::ci_runs::logfind::read(&kept), crate::ci_runs::logfind::read(log));
        assert_eq!(crate::ci_runs::logfind::read(&kept).flaky.len(), 1);
    }

    #[test]
    fn scrub_removes_every_identity_and_keeps_the_structure() {
        let mut v = sample();
        scrub(&mut v, "real.example.net", "jdoe", &mut BTreeMap::new());
        let text = v.to_string();
        for real in [
            "jdoe",
            "Jane",
            "Doe",
            "real.example.net",
            "janedoe",
            "Town",
            "0123abcd",
            "box-1",
            "box-2",
            "noreply",
        ] {
            assert!(!text.contains(real), "{real} survived: {text}");
        }
        assert_eq!(v["actor"]["login"], "user");
        assert_eq!(v["actor"]["full_name"], "Example User");
        assert_eq!(v["actor"]["email"], "user@example.com");
        assert_eq!(v["actor"]["avatar_url"], "https://gitea.invalid/avatar.png");
        assert_eq!(v["repository"]["full_name"], "example/paddock");
        assert_eq!(v["repository"]["clone_url"], "https://gitea.invalid/example/paddock.git");
        assert_eq!(v["repository"]["avatar_url"], "");
        assert_eq!(v["id"], 7);
        assert_eq!(v["path"], "ci.yml@refs/heads/main");
    }

    #[test]
    fn runners_keep_one_stable_name_each_and_empty_or_undefined_stay() {
        let mut v = sample();
        scrub(&mut v, "real.example.net", "jdoe", &mut BTreeMap::new());
        let names: Vec<&str> = v["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|j| j["runner_name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["runner-1", "runner-2", "runner-1", "", "undefined"]);
    }

    #[test]
    fn the_recorder_scrubs_what_it_writes_and_trims_the_logs() {
        let mut f = Fake::default();
        let api = "https://real.example.net/api/v1/repos/jdoe/paddock/actions";
        f.json(&format!("{api}/runs/7"), sample());
        f.json(
            &format!("{api}/runs/7/jobs?limit=50&page=1"),
            json!({"total_count": 1, "jobs": [{"id": 9, "name": "j", "conclusion": "failure", "runner_name": "box-1", "steps": []}]}),
        );
        let vol = "/Volumes";
        f.log(9, &format!("2026-01-01T00:00:00.0Z Job: rust-test\nnoise from box-1 and Jane Doe\n##[error]failed in {vol}/realdisk7/gitea-runners/box-1/work/abc\n::error::move the checkout to {vol}/realdisk7/ci/home/src/job-s3\n2026-01-01T00:00:01.0Z      Summary [ 1.0s] 2 tests run: 1 passed, 1 failed\n"));
        let files = record(&mut f, "https://real.example.net", "jdoe/paddock", "t", &[7], &mut |_| {}).unwrap();
        let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["log-9.txt", "jobs-7.json", "run-7.json", "runs-1.json"]);
        for (n, text) in &files {
            for real in ["jdoe", "Jane", "real.example.net", "box-1", "realdisk7", "noreply"] {
                assert!(!text.contains(real), "{n} holds {real}");
            }
        }
        let log = &files[0].1;
        assert!(
            log.contains("Job: rust-test") && log.contains("Summary") && !log.contains("noise"),
            "{log}"
        );
        assert!(files[3].1.contains("\"total_count\": 1"));
    }

    /// Run 9846: the compile error that failed a Windows job (`error[E0433]`) was trimmed away, so a fixture could not show it.
    #[test]
    fn a_rustc_error_line_is_kept_and_a_script_line_that_only_echoes_an_error_is_not() {
        let log = "2026-01-01T00:00:00.0Z command -v rustup || { echo \"::error::rustup is not installed\"; exit 1; }\n\
                   2026-01-01T00:00:01.0Z error[E0433]: failed to resolve: use of undeclared type `CacheReason`\n";
        let kept = trim_log(log, "real.example.net", "jdoe");
        assert!(kept.contains("error[E0433]: failed to resolve"), "{kept}");
        assert!(!kept.contains("rustup"), "{kept}");
    }

    /// A recorded log names no real host: a URL host that is not a placeholder is rewritten, a placeholder is kept (C110 reads the logs).
    #[test]
    fn a_recorded_log_names_no_real_host_but_keeps_placeholders() {
        let kept = trim_log(
            "::group::Run # https://rust-lang.zulipchat.com/#narrow/x\nPASS [ 0.1s] a::b\n",
            "",
            "",
        );
        assert!(
            kept.contains("https://gitea.invalid/#narrow/x") && !kept.contains("zulipchat"),
            "{kept}"
        );
        assert_eq!(trim_log(&kept, "", ""), kept, "idempotent");
        let l = placeholder_url_hosts(
            "clone ssh://git@10.0.0.7:2222/o/r.git https://gitea.invalid/a http://localhost:3000/b https://example.invalid/c",
        );
        assert_eq!(
            l,
            "clone ssh://git@gitea.invalid:2222/o/r.git https://gitea.invalid/a http://localhost:3000/b https://example.invalid/c"
        );
    }

    /// A repository path with a `home/<name>` folder is not a home folder: its name is kept (`runner-lost-disk-access`, log 72491), so the
    /// vitest reader matches the recorded line as it matched the real one. A real one at the start of a path or after a space is scrubbed.
    #[test]
    fn a_repository_folder_named_home_is_not_a_home_folder() {
        let log = "2026-01-01T00:00:00.0Z  \u{2713} app src/app/home/user-card.spec.ts (3 tests) 5ms\n";
        let kept = trim_log(log, "", "");
        assert!(kept.contains("src/app/home/user-card.spec.ts"), "{kept}");
        assert_eq!(trim_log(&kept, "", ""), kept, "idempotent");
        let home = trim_log("::error::failed in /home/jdoe/src and (/Users/jane/x)\n", "", "");
        assert!(home.contains("/home/user/src") && home.contains("(/Users/user/x)"), "{home}");
    }

    /// Run 11224: nextest pads its counters (`[ 1/20]`, `( 1/10)`), the recorder kept only `[10/20]` and above, and the fixture held 11 of 20
    /// iterations. The recorder keeps what the reader reads (`nextest_log::ITERATION`, one definition).
    #[test]
    fn a_stress_status_line_with_a_padded_counter_is_kept() {
        let log = "2026-01-01T00:00:00.0Z         PASS [   0.070s] [ 1/20] ( 1/10) paddock-dev::it a::b\n\
                   2026-01-01T00:00:01.0Z         PASS [   0.070s] [10/20] (10/10) paddock-dev::it a::c\n\
                   2026-01-01T00:00:02.0Z         PASS [   0.004s] [1/1] ( 9/13) bin d\n";
        let kept = trim_log(log, "real.example.net", "jdoe");
        assert_eq!(kept.lines().count(), 3, "{kept}");
        // What the recorder keeps, the stress reader counts (one pattern, ER-22).
        assert_eq!(
            super::super::run_test::read_stress(&kept)
                .tests
                .values()
                .map(|t| t.passed)
                .sum::<u32>(),
            3
        );
    }

    #[test]
    fn an_identity_inside_a_kept_error_line_is_scrubbed() {
        let mut f = Fake::default();
        let api = "https://real.example.net/api/v1/repos/jdoe/paddock/actions";
        f.json(&format!("{api}/runs/8"), sample());
        f.json(
            &format!("{api}/runs/8/jobs?limit=50&page=1"),
            json!({"total_count": 1, "jobs": [{"id": 10, "conclusion": "failure"}]}),
        );
        let vol = "/Volumes";
        f.log(
            10,
            &format!(
                "::error::push to https://real.example.net/jdoe/paddock failed for jdoe in /Users/janedoe/src and /home/jdoe2/x and \
                 C:\\Users\\JaneD\\AppData and C:/Users/JaneD/y and \"{vol}/realdisk8\"/z\n"
            ),
        );
        let files = record(&mut f, "https://real.example.net", "jdoe/paddock", "t", &[8], &mut |_| {}).unwrap();
        let log = &files[0].1;
        for real in ["real.example.net", "jdoe", "janedoe", "JaneD", "realdisk8"] {
            assert!(!log.contains(real), "the kept line holds {real}: {log}");
        }
        assert!(log.contains("::error::") && log.contains("gitea.invalid/example/paddock"), "{log}");
        assert!(log.contains("/Users/user/src") && log.contains("/home/user/x"), "{log}");
        assert!(log.contains("\"/Volumes/disk\"/z"), "the quote ends the disk name: {log}");
    }

    #[test]
    fn the_plan_scope_line_and_the_logs_of_passed_jobs_are_recorded_and_a_skipped_job_has_none() {
        let mut f = Fake::default();
        let api = "https://real.example.net/api/v1/repos/jdoe/paddock/actions";
        f.json(&format!("{api}/runs/11"), sample());
        f.json(
            &format!("{api}/runs/11/jobs?limit=50&page=1"),
            json!({"total_count": 3, "jobs": [{"id": 1, "name": "plan", "conclusion": "success"},
                {"id": 2, "name": "crates", "conclusion": "success"}, {"id": 3, "name": "ui", "conclusion": "skipped"}]}),
        );
        f.log(
            1,
            "2026-01-01T00:00:00.0Z noise\nplan scope: {\"v\":2}\nplan verdict: complete=true\n",
        );
        f.log(2, "Job: crates\nnoise\n     Summary [ 1.0s] 2 tests run: 2 passed\n");
        let files = record(&mut f, "https://real.example.net", "jdoe/paddock", "t", &[11], &mut |_| {}).unwrap();
        let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["log-1.txt", "log-2.txt", "jobs-11.json", "run-11.json", "runs-1.json"]);
        assert!(
            files[0].1.contains("plan scope: {\"v\":2}")
                && files[0].1.contains("plan verdict: complete=true")
                && !files[0].1.contains("noise")
        );
        assert!(files[1].1.contains("Summary") && !files[1].1.contains("noise"));
    }

    #[test]
    fn a_rerun_records_the_log_of_each_failed_job_of_an_earlier_attempt() {
        let mut f = Fake::default();
        let api = "https://real.example.net/api/v1/repos/jdoe/paddock/actions";
        let mut run = sample();
        run["run_attempt"] = json!(2);
        f.json(&format!("{api}/runs/12"), run);
        f.json(
            &format!("{api}/runs/12/jobs?limit=50&page=1"),
            json!({"total_count": 0, "jobs": []}),
        );
        f.json(
            &format!("{api}/runs/12/attempts/1/jobs?limit=50&page=1"),
            json!({"total_count": 2, "jobs": [{"id": 7, "name": "ui", "conclusion": "failure"}, {"id": 8, "name": "x", "conclusion": "success"}]}),
        );
        f.log(7, "2026-01-01T00:00:00.0Z noise\n2026-01-01T00:00:01.0Z Success - Post a\n2026-01-01T00:00:02.0Z Cleaning up container for job ui\n");
        let files = record(&mut f, "https://real.example.net", "jdoe/paddock", "t", &[12], &mut |_| {}).unwrap();
        let (_, text) = files
            .iter()
            .find(|(n, _)| n == "log-7.txt")
            .expect("the failed job's log is recorded");
        assert!(
            text.contains("Success - Post a") && text.contains("Cleaning up container") && !text.contains("noise"),
            "{text}"
        );
        assert!(
            files.iter().all(|(n, _)| n != "log-8.txt"),
            "a job that passed in that attempt has no log recorded"
        );
    }

    #[test]
    fn a_rerun_records_the_jobs_of_each_earlier_attempt() {
        let mut f = Fake::default();
        let api = "https://real.example.net/api/v1/repos/jdoe/paddock/actions";
        let mut run = sample();
        run["run_attempt"] = json!(3);
        f.json(&format!("{api}/runs/12"), run);
        f.json(
            &format!("{api}/runs/12/jobs?limit=50&page=1"),
            json!({"total_count": 0, "jobs": []}),
        );
        for n in 1..=2 {
            f.json(
                &format!("{api}/runs/12/attempts/{n}/jobs?limit=50&page=1"),
                json!({"total_count": 1, "jobs": [{"id": n, "name": "crates", "conclusion": "failure", "runner_name": "box-1"}]}),
            );
        }
        let files = record(&mut f, "https://real.example.net", "jdoe/paddock", "t", &[12], &mut |_| {}).unwrap();
        let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            [
                "attempt-12-1.json",
                "attempt-12-2.json",
                "jobs-12.json",
                "run-12.json",
                "runs-1.json"
            ]
        );
        assert!(!files[0].1.contains("box-1"), "the attempt's runner is scrubbed: {}", files[0].1);
    }

    #[test]
    fn a_trials_head_commit_is_recorded_with_its_parents_only() {
        let mut f = Fake::default();
        let api = "https://real.example.net/api/v1/repos/jdoe/paddock";
        let mut run = sample();
        run["head_branch"] = json!("trial/feat/x");
        run["head_sha"] = json!("aaaa");
        f.json(&format!("{api}/actions/runs/13"), run);
        f.json(
            &format!("{api}/actions/runs/13/jobs?limit=50&page=1"),
            json!({"total_count": 0, "jobs": []}),
        );
        f.json(
            &format!("{api}/git/commits/aaaa"),
            json!({"sha": "aaaa", "author": {"name": "Jane Doe", "email": "jane@real.example.net"}, "parents": [{"sha": "bbbb", "url": "x"}, {"sha": "cccc", "url": "y"}]}),
        );
        let files = record(&mut f, "https://real.example.net", "jdoe/paddock", "t", &[13], &mut |_| {}).unwrap();
        let (name, text) = &files[0];
        assert_eq!(name, "commit-aaaa.json");
        let v: Value = serde_json::from_str(text).unwrap();
        assert_eq!(v, json!({"sha": "aaaa", "parents": [{"sha": "bbbb"}, {"sha": "cccc"}]}));
    }

    /// A server with one run that has one artifact: the list, the redirect of its download (with a signature) and its zip.
    struct WithArtifact;
    impl Http for WithArtifact {
        fn get_json(&mut self, url: &str, _token: &str) -> Result<Value, String> {
            let api = "https://real.example.net/api/v1/repos/jdoe/paddock/actions";
            if url == format!("{api}/runs/5") {
                Ok(json!({"id": 5, "run_attempt": 1, "head_branch": "main", "head_sha": "aaaa"}))
            } else if url == format!("{api}/runs/5/jobs?limit=50&page=1") {
                Ok(json!({"total_count": 0, "jobs": []}))
            } else if url == format!("{api}/runs/5/artifacts?limit=50&page=1") {
                Ok(json!({"total_count": 2, "artifacts": [
                    {"id": 41, "name": "plan-record", "expired": false, "archive_download_url": format!("{api}/artifacts/41/zip")},
                    {"id": 42, "name": "gone", "expired": true}]}))
            } else {
                Err("curl exited with 22: error: 404".into())
            }
        }
        fn get_redirect(&mut self, url: &str, _token: &str) -> Result<Option<String>, String> {
            assert!(url.ends_with("/artifacts/41/zip"), "an expired artifact is never downloaded: {url}");
            Ok(Some(format!("{}/raw?sig=SECRET&expires=1", url)))
        }
        fn get_bytes(&mut self, url: &str, _token: &str, _max: u64) -> Result<Vec<u8>, String> {
            assert!(url.ends_with("/artifacts/41/zip"), "{url}");
            Ok(vec![0x50, 0x4b, 0x00, 0xff])
        }
    }

    #[test]
    fn a_runs_artifacts_are_recorded_as_list_redirect_and_hex_without_secrets() {
        let files = record(
            &mut WithArtifact,
            "https://real.example.net",
            "jdoe/paddock",
            "t",
            &[5],
            &mut |_| {},
        )
        .unwrap();
        let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            [
                "artifacts-5.json",
                "artifact-41.redirect.txt",
                "artifact-41.zip.hex",
                "jobs-5.json",
                "run-5.json",
                "runs-1.json"
            ]
        );
        let get = |n: &str| files.iter().find(|(x, _)| x == n).unwrap().1.clone();
        assert_eq!(
            get("artifact-41.redirect.txt").trim(),
            "https://gitea.invalid/api/v1/repos/example/paddock/actions/artifacts/41/zip/raw"
        );
        assert_eq!(unhex(&get("artifact-41.zip.hex")), Some(vec![0x50, 0x4b, 0x00, 0xff]));
        for (n, text) in &files {
            for secret in ["SECRET", "jdoe", "real.example.net"] {
                assert!(!text.contains(secret), "{n} holds {secret}");
            }
        }
        // The hex reader refuses what is no hex.
        assert_eq!(unhex("abc"), None);
        assert_eq!(unhex("zz"), None);
    }

    #[test]
    fn a_shape_name_is_one_folder_name() {
        for ok in ["green-train", "push-reused", "run9167"] {
            assert!(valid_shape(ok), "{ok}");
        }
        for bad in ["", "-a", "a-", "a--b", "A", "a/b", "../x", "a b", "a_b"] {
            assert!(!valid_shape(bad), "{bad}");
        }
    }
}

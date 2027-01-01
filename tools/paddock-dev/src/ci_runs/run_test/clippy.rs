// ci-runs-reader: `ci run-test --clippy`, the findings of Clippy from the results of its run
//! `ci run-test --clippy`: Clippy over a workspace, or over named packages of it, on the Linux CI machine instead of the Mac. The looks are the push
//! check's ([`crate::clippy_forms`]), and the findings come back as text. Nothing takes this run as proof: no landing reads `run-test.yml`, and no
//! push keeps a record of it.
#[cfg(test)]
mod tests;

use super::{ARTIFACT, Reading, Request, Tool, Verdict, has_ended, read_artifact, test_job, tool_line};
use crate::ci_runs::client::{Client, RunInfo};
use crate::clippy_forms::Packages;
use crate::job_outcome::JobOutcome;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// The entry of [`ARTIFACT`] that names the looks, one on a line (`ci clippy-args`). The answer of each lies beside it as `<its name>.json`.
pub const LOOKS: &str = "clippy-looks.txt";

/// What the run leaves out, said in every report.
const NOT_WINDOWS: &str = "not looked at: the code as Windows builds it. Microsoft's files are not on the Linux machine for this yet. Next step: nothing for \
                           now, the push check on the Mac looks at it";

/// What Clippy or the compiler said, once.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Finding {
    /// `<file>:<line>:<column>`, from the top of the repository. `None`: it is about no place.
    pub at: Option<String>,
    /// The text as cargo shows it.
    pub text: String,
}

/// What one look said.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Look {
    /// Its findings that end it red.
    pub errors: BTreeSet<Finding>,
    /// Its other findings.
    pub warnings: BTreeSet<Finding>,
    /// The packages of this repository that it built or said something about.
    pub packages: BTreeSet<String>,
    /// Whether the build ended well; `None`: its answer has no end.
    pub ended_well: Option<bool>,
}

impl Look {
    /// Reads the messages of `cargo clippy --message-format=json`, run in the folder `ws`.
    ///
    /// # Errors
    /// A line is no message of cargo.
    pub fn read(ws: &str, text: &str) -> Result<Look, String> {
        let mut look = Look::default();
        for (n, line) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
            let message: Value = serde_json::from_str(line).map_err(|why| format!("line {} is no message of cargo: {why}", n + 1))?;
            // A package from a folder has that folder as its id; a foreign one has its registry.
            let ours = message["package_id"].as_str().filter(|id| id.starts_with("path+"));
            look.packages.extend(ours.map(str::to_string));
            match message["reason"].as_str() {
                Some("build-finished") => look.ended_well = message["success"].as_bool(),
                Some("compiler-message") => {
                    let said = &message["message"];
                    let found = Finding {
                        at: place(ws, said),
                        text: said["rendered"].as_str().unwrap_or_default().trim_end().to_string(),
                    };
                    if said["level"].as_str().is_some_and(|l| l.starts_with("error")) {
                        look.errors.insert(found);
                    } else {
                        look.warnings.insert(found);
                    }
                }
                _ => {}
            }
        }
        Ok(look)
    }
}

/// Where `said` points to. Cargo names a file of the workspace from its folder, `ws`, and any other whole.
fn place(ws: &str, said: &Value) -> Option<String> {
    let span = said["spans"].as_array()?.iter().find(|s| s["is_primary"] == true)?;
    let file = span["file_name"].as_str()?.replace('\\', "/");
    let file = if file.starts_with('/') { file } else { format!("{ws}/{file}") };
    Some(format!("{file}:{}:{}", span["line_start"], span["column_start"]))
}

/// Each look by its name, with its answer or why there is none.
pub type Looks = Vec<(String, Result<Look, String>)>;

/// What a run of Clippy says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClippyReport {
    /// The run's id.
    pub run: u64,
    /// The job's page, where its log reads.
    pub job_url: Option<String>,
    /// The first error of the job's failed step.
    pub job_error: Option<String>,
    /// The commit that was looked at.
    pub head: String,
    /// Whose `./dev` the job started, as its log says.
    pub tool: Option<String>,
    /// What each look said.
    pub looks: Looks,
    /// The verdict.
    pub verdict: Verdict,
}

/// The looks that the results in `zip` name, in the folder `ws`.
fn looks_of(zip: &[u8], ws: &str) -> Result<Looks, String> {
    use crate::ci_runs::{artifact::unzip_one, results::MAX_FILE_BYTES};
    let text = |name: &str| unzip_one(zip, name, MAX_FILE_BYTES).map(|b| String::from_utf8_lossy(&b).into_owned());
    let names = text(LOOKS).map_err(|why| format!("which looks were asked for is not known: {why}"))?;
    let look = |line: &str| {
        let name = line.split_whitespace().next()?.to_string();
        let answer = text(&format!("{name}.json")).and_then(|t| Look::read(ws, &t));
        Some((name, answer))
    };
    Ok(names.lines().filter_map(look).collect())
}

/// The look, when it is an answer, red or green; else why it is none.
fn answer(look: &Result<Look, String>) -> Result<&Look, String> {
    let look = look.as_ref().map_err(String::clone)?;
    match look.ended_well {
        _ if !look.errors.is_empty() => Ok(look),
        None => Err("its answer stops before the end".into()),
        Some(false) => Err("cargo failed and named no finding".into()),
        Some(true) if look.packages.is_empty() => Err("it looked at no package of this repository".into()),
        Some(true) => Ok(look),
    }
}

/// The verdict of the looks of a job. A finding is red, whatever became of the other looks; green needs the end of every look and of the job.
fn judge(looks: &Result<Looks, String>, job: &JobOutcome) -> Verdict {
    let looks = match looks {
        Ok(looks) if !looks.is_empty() => looks,
        Ok(_) => return Verdict::NotMeasured("the run names no look".into()),
        Err(why) => return Verdict::NotMeasured(why.clone()),
    };
    if looks.iter().any(|(_, l)| l.as_ref().is_ok_and(|l| !l.errors.is_empty())) {
        return Verdict::Red;
    }
    if let Some((name, why)) = looks.iter().find_map(|(name, l)| Some((name, answer(l).err()?))) {
        return Verdict::NotMeasured(format!("{name}: {why}"));
    }
    match job {
        JobOutcome::Passed => Verdict::Green,
        other => Verdict::NotMeasured(format!("the looks found nothing, and the job didn't end well ({other:?})")),
    }
}

/// Reads the run that the server has just told of, as soon as its job has ended.
///
/// # Errors
/// The server could not be asked, or the job has ended and its results can't be read yet.
pub(super) fn reading(client: &mut Client, info: &RunInfo, ws: &str) -> Result<Reading<ClippyReport>, String> {
    let run = info.id;
    let mut report = Box::new(ClippyReport {
        run,
        job_url: None,
        job_error: None,
        head: info.head_sha.clone(),
        tool: None,
        looks: Vec::new(),
        verdict: Verdict::NotMeasured(format!("run {run} has not finished ({})", info.status)),
    });
    let jobs = client
        .all_jobs(run)?
        .ok_or_else(|| format!("the server has no job list for run {run}"))?;
    let job = test_job(&jobs);
    if !info.finished() && !job.is_some_and(has_ended) {
        return Ok(Reading::Going(report));
    }
    let Some(job) = job else {
        report.verdict = Verdict::NotMeasured(format!("run {run} has no job that ran (conclusion {:?})", info.conclusion));
        return Ok(Reading::Over(report));
    };
    let (log, results) = (client.log(job.id)?, read_artifact(client, run));
    // The job has only just ended, and the server may not have stored everything yet.
    if !info.finished() && job.outcome != JobOutcome::Cancelled {
        let unread = match (&log, &results) {
            (None, _) => Some("its log is not there"),
            (_, Err(why)) => Some(why.as_str()),
            _ => None,
        };
        if let Some(why) = unread {
            return Err(format!("Clippy has ended in run {run}, and what it said can't be read yet: {why}"));
        }
    }
    let looks = results.and_then(|zip| looks_of(&zip, ws));
    report.verdict = judge(&looks, &job.outcome);
    report.looks = crate::log_text::or_warn(looks, &format!("what Clippy said in run {run} is not known")).unwrap_or_default();
    report.job_url = Some(job.html_url.clone()).filter(|u| !u.is_empty());
    report.tool = log.as_deref().and_then(tool_line);
    report.job_error = (job.outcome == JobOutcome::Failed)
        .then(|| crate::ci_runs::step_log::first_error(log.as_deref(), job.failed_spans.first()).to_string());
    Ok(Reading::Over(report))
}

impl ClippyReport {
    /// The text lines: each finding with its place first, then what was looked at and the verdict.
    pub fn text(&self, packages: &Packages) -> String {
        let mut out = vec![format!("run {}: log {}", self.run, self.job_url.as_deref().unwrap_or("not there"))];
        out.push(format!("tool: {}", self.tool.as_deref().unwrap_or("not named in the log")));
        // The library and its tests are built apart, so one place is often named twice, and in a second look again.
        let mut said = BTreeSet::new();
        for look in self.looks.iter().filter_map(|(_, l)| l.as_ref().ok()) {
            for f in look.errors.iter().chain(&look.warnings).filter(|f| said.insert(*f)) {
                out.push(format!("\n{}\n{}", f.at.as_deref().unwrap_or("(no place)"), f.text));
            }
        }
        out.push(String::new());
        for (name, look) in &self.looks {
            out.push(match answer(look) {
                Ok(l) => format!(
                    "{name}: {} errors, {} warnings; {} packages of this repository were read",
                    l.errors.len(),
                    l.warnings.len(),
                    l.packages.len()
                ),
                Err(why) => format!("{name}: no answer: {why}"),
            });
        }
        out.push(NOT_WINDOWS.into());
        if let Packages::Named(names) = packages {
            out.push(format!(
                "looked at {} alone; the push check looks at the whole workspace",
                names.join(", ")
            ));
        }
        if let (Some(e), Verdict::NotMeasured(_)) = (&self.job_error, &self.verdict) {
            out.push(format!("job failed: {e}"));
        }
        out.push(match &self.verdict {
            Verdict::Green => "verdict: green. It counts for no push and no landing".into(),
            Verdict::Red => "verdict: red".into(),
            Verdict::NotMeasured(why) => format!("verdict: not measured: {why}"),
        });
        out.join("\n")
    }

    /// The JSON data.
    pub fn data(&self, req: &Request, tool: &Tool, packages: &Packages) -> Value {
        let found = |all: &BTreeSet<Finding>| all.iter().map(|f| json!({"at": f.at, "text": f.text})).collect::<Vec<_>>();
        let looks = self.looks.iter().map(|(name, look)| match answer(look) {
            Ok(l) => {
                json!({"name": name, "errors": found(&l.errors), "warnings": found(&l.warnings), "packages": l.packages.len()})
            }
            Err(why) => json!({"name": name, "no_answer": why}),
        });
        json!({
            "run": self.run,
            "job_url": self.job_url,
            "job_error": self.job_error,
            "head": self.head,
            "tool": self.tool,
            "looks": looks.collect::<Vec<_>>(),
            "windows": NOT_WINDOWS,
            "results": ARTIFACT,
            "verdict": match &self.verdict {
                Verdict::Green => json!("green"),
                Verdict::Red => json!("red"),
                Verdict::NotMeasured(why) => json!({"not_measured": why}),
            },
            "request": {"os": req.os.input(), "workspace": req.workspace, "packages": packages.to_string(), "ref": req.git_ref, "tool": tool.to_string()},
        })
    }
}

/// Refuses a name that no package of the workspace has at `at`, before a machine starts for it.
///
/// # Errors
/// A name is unknown, or the packages can't be read.
pub(super) fn check_packages(git: &crate::git::Git<'_>, at: &str, req: &Request, packages: &Packages) -> Result<(), String> {
    let Packages::Named(asked) = packages else { return Ok(()) };
    let ws = req.workspace.as_str();
    let files = git
        .paths(&["ls-tree", "-r", "-z", "--name-only", at, "--", ws])
        .map_err(|e| format!("which packages {ws} has is not known: {}", e.stderr))?;
    let manifests: Vec<String> = files.into_iter().filter(|f| f.ends_with("/Cargo.toml")).collect();
    let mut texts = Vec::new();
    // per-item: one reader answers them all, in this process
    for m in &manifests {
        texts.extend(git.text_at(at, m)?.map(|t| (m.as_str(), t)));
    }
    let texts = texts.iter().map(|(m, t)| (*m, t.as_str())).collect();
    let there: BTreeSet<String> = crate::os_placement::member_packages(ws, &manifests, &texts)
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    match asked.iter().find(|n| !there.contains(*n)) {
        None => Ok(()),
        Some(n) => Err(format!(
            "{ws} has no package {n} on {}. Its {} packages are: {}. Next step: take the name from there, or push the commit that adds the package",
            req.git_ref,
            there.len(),
            there.into_iter().collect::<Vec<_>>().join(", ")
        )),
    }
}

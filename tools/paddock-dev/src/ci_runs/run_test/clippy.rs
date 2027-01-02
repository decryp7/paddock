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
use std::collections::{BTreeMap, BTreeSet};

/// The entry of [`ARTIFACT`] that names the looks, one on a line (`ci clippy-args`). The answer of each lies beside it as
/// `<its name>.json`, or [`LOOKS_LEFT_OUT`] says why it was left out.
pub const LOOKS: &str = "clippy-looks.txt";

/// The entry of [`ARTIFACT`] that says why the job left out every look for Windows. Empty: it didn't.
pub const LOOKS_LEFT_OUT: &str = "clippy-windows-left-out.txt";

/// The entry of [`ARTIFACT`] with `cargo metadata` of the workspace: its packages, as the messages of Clippy name them.
pub const MEMBERS: &str = "clippy-members.json";

/// Why the code for macOS is never looked at here, and who does.
const NOT_MACOS: &str = "only a Mac can build it. The push check on the Mac and CI look at it";

/// What Clippy or the compiler said, once.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Finding {
    /// `<file>:<line>:<column>`, from the top of the repository; a file that is not ours has its whole path. `None`: it is about no place.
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
    /// The ids of the packages that it built or said something about. A build script alone is no look at its package.
    pub packages: BTreeSet<String>,
    /// Whether the build ended well; `None`: its answer has no end.
    pub ended_well: Option<bool>,
}

impl Look {
    /// Reads the messages of `cargo clippy --message-format=json`, run in the folder `ws` of the repository that lay at `top` (`None`: not known).
    ///
    /// # Errors
    /// A line is no message of cargo.
    pub fn read(top: Option<&str>, ws: &str, text: &str) -> Result<Look, String> {
        let mut look = Look::default();
        for (n, line) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
            let message: Value = serde_json::from_str(line).map_err(|why| format!("line {} is no message of cargo: {why}", n + 1))?;
            let script = message["target"]["kind"][0] == "custom-build";
            let built = matches!(message["reason"].as_str(), Some("compiler-artifact" | "compiler-message"));
            look.packages
                .extend(message["package_id"].as_str().filter(|_| built && !script).map(str::to_string));
            match message["reason"].as_str() {
                Some("build-finished") => look.ended_well = message["success"].as_bool(),
                Some("compiler-message") => {
                    let said = &message["message"];
                    let found = Finding {
                        at: place(top, ws, said),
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

/// Where `said` points to. Cargo names a file of the workspace from its folder, `ws`, and any other whole: also our shared crates, when `ws` is
/// the kit or an app.
fn place(top: Option<&str>, ws: &str, said: &Value) -> Option<String> {
    let span = said["spans"].as_array()?.iter().find(|s| s["is_primary"] == true)?;
    let file = span["file_name"].as_str()?.replace('\\', "/");
    let file = match top.and_then(|top| file.strip_prefix(top)?.strip_prefix('/')) {
        Some(ours) => ours.to_string(),
        None if file.starts_with('/') => file,
        None => format!("{ws}/{file}"),
    };
    Some(format!("{file}:{}:{}", span["line_start"], span["column_start"]))
}

/// What became of something that was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// Clippy read it.
    LookedAt,
    /// Clippy read it in a look that ended with an error. Then it may have left out a part: the tests of a package need more than its library.
    LookedAtInPart,
    /// It was to be looked at, and there is no answer: why.
    NotReached(String),
    /// It was left out on purpose: why, and who looks at it.
    NotLookedAt(String),
}

/// One part of what was asked for, with its answer. Together they are the head of the report, and the verdict comes from them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// The system whose code it is.
    pub system: &'static str,
    /// The look ([`crate::clippy_forms::Form`]); `None`: every one.
    pub form: Option<String>,
    /// The packages, in words.
    pub packages: String,
    /// The answer.
    pub answer: Answer,
}

/// What the looks of the job say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Said {
    /// The name of each package of the workspace, by its id.
    members: BTreeMap<String, String>,
    /// Each look that the job was to do.
    looks: Vec<OneLook>,
}

/// A look that the job was to do.
#[derive(Debug, Clone, PartialEq, Eq)]
struct OneLook {
    name: String,
    /// The system whose code it reads.
    system: &'static str,
    /// Why the job left it out, when it did.
    left_out: Option<String>,
    /// Its answer, or why there is none.
    answer: Result<Look, String>,
}

/// The systems that a job on Linux can read code for.
const LINUX: &str = "Linux";
const WINDOWS: &str = "Windows";

/// What was asked for in `req`, each part with its answer.
fn asked_for(said: &Result<Said, String>, req: &Request) -> Vec<Asked> {
    let (every, wanted) = wanted(said.as_ref().ok(), req);
    let part = |system, form: Option<&str>, packages: &str, answer| Asked {
        system,
        form: form.map(str::to_string),
        packages: packages.to_string(),
        answer,
    };
    let mut out = Vec::new();
    match said {
        Err(why) => out.push(part("Linux and Windows", None, &every, Answer::NotReached(why.clone()))),
        Ok(s) => {
            for l in &s.looks {
                out.extend(
                    answers_of(l, &s.members, &every, &wanted)
                        .into_iter()
                        .map(|(p, a)| part(l.system, Some(&l.name), &p, a)),
                );
            }
            let has = |system| s.looks.iter().any(|l| l.system == system);
            if !has(LINUX) {
                out.push(part(LINUX, None, &every, Answer::NotReached("the run names no look".into())));
            }
            if !has(WINDOWS) {
                out.push(part(
                    WINDOWS,
                    None,
                    &every,
                    Answer::NotLookedAt(crate::clippy_forms::windows_skip_reason(&req.workspace)),
                ));
            }
        }
    }
    out.push(part("macOS", None, &every, Answer::NotLookedAt(NOT_MACOS.into())));
    out
}

/// What became of the `wanted` packages in one look: which, in words, and the answer.
fn answers_of(l: &OneLook, members: &BTreeMap<String, String>, every: &str, wanted: &BTreeSet<String>) -> Vec<(String, Answer)> {
    if let Some(why) = &l.left_out {
        return vec![(every.into(), Answer::NotLookedAt(why.clone()))];
    }
    let look = match answer(&l.answer) {
        Ok(look) => look,
        Err(why) => return vec![(every.into(), Answer::NotReached(why))],
    };
    let read: BTreeSet<&String> = look.packages.iter().filter_map(|id| members.get(id)).collect();
    let (there, not): (Vec<&String>, Vec<&String>) = wanted.iter().partition(|n| read.contains(n));
    let whole = look.ended_well == Some(true);
    let looked = if whole { Answer::LookedAt } else { Answer::LookedAtInPart };
    if not.is_empty() {
        return vec![(every.into(), looked)];
    }
    let why = match look.ended_well {
        Some(true) => "cargo ended well and built nothing of it",
        Some(false) => "it needs something that has an error",
        None => "the answer stops before the end",
    };
    let mut out = vec![(joined(&not), Answer::NotReached(why.into()))];
    if !there.is_empty() {
        out.insert(0, (joined(&there), looked));
    }
    out
}

/// The packages that were asked for, in words and by name.
fn wanted(said: Option<&Said>, req: &Request) -> (String, BTreeSet<String>) {
    if let Some(Packages::Named(names)) = &req.clippy {
        return (names.join(", "), names.iter().cloned().collect());
    }
    let all: BTreeSet<String> = said.map(|s| s.members.values().cloned().collect()).unwrap_or_default();
    (format!("every package of {}", req.workspace), all)
}

/// Names in one line.
fn joined(names: &[&String]) -> String {
    names.iter().map(|n| n.as_str()).collect::<Vec<_>>().join(", ")
}

/// Findings, each once, with where they come from when not every look has them: "only in: Windows" tells why a look on the Mac finds nothing there.
pub type Found = BTreeMap<Finding, Option<String>>;

/// The findings that `of` takes from each look.
fn found(looks: &[OneLook], of: fn(&Look) -> &BTreeSet<Finding>) -> Found {
    let every: BTreeSet<&Finding> = looks.iter().flat_map(|l| &l.answer).flat_map(of).collect();
    every.into_iter().map(|f| (f.clone(), origin(looks, of, f))).collect()
}

/// Where `f` comes from; `None`: every look has it. Only a look that ended well can say that it hasn't: one that stopped early perhaps never came
/// to that place.
fn origin(looks: &[OneLook], of: fn(&Look) -> &BTreeSet<Finding>, f: &Finding) -> Option<String> {
    let done = looks.iter().filter(|l| l.left_out.is_none());
    let (with, without): (Vec<&OneLook>, Vec<&OneLook>) = done.partition(|l| l.answer.as_ref().is_ok_and(|a| of(a).contains(f)));
    if without.is_empty() {
        return None;
    }
    let names = |those: &[&OneLook]| {
        those
            .iter()
            .map(|l| format!("{}, {}", l.system, l.name))
            .collect::<Vec<_>>()
            .join("; ")
    };
    let ended = |l: &OneLook| l.answer.as_ref().is_ok_and(|a| a.ended_well == Some(true));
    let open: Vec<&OneLook> = without.into_iter().filter(|l| !ended(l)).collect();
    Some(if open.is_empty() {
        format!("only in: {}", names(&with))
    } else {
        format!("from: {}. Not known for {}: it didn't finish", names(&with), names(&open))
    })
}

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
    /// What was asked for, each part with its answer.
    pub asked: Vec<Asked>,
    /// The findings that end a look red. The library and its tests are built apart, and a second look reads the same code: each finding is here once.
    pub errors: Found,
    /// The other findings.
    pub warnings: Found,
    /// The verdict.
    pub verdict: Verdict,
}

/// What the results in `zip` hold of the looks in the folder `ws`.
fn said_in(zip: &[u8], ws: &str) -> Result<Said, String> {
    use crate::ci_runs::{artifact::unzip_one, results::MAX_FILE_BYTES};
    let text = |name: &str| unzip_one(zip, name, MAX_FILE_BYTES).map(|b| String::from_utf8_lossy(&b).into_owned());
    let unknown = |why: String| format!("which packages and looks were asked for is not known: {why}");
    let workspace: Value = serde_json::from_str(&text(MEMBERS).map_err(unknown)?).map_err(|e| unknown(format!("{MEMBERS}: {e}")))?;
    let list = |key: &str| {
        workspace[key]
            .as_array()
            .ok_or_else(|| unknown(format!("{MEMBERS} has no `{key}`")))
    };
    let own = list("workspace_members")?;
    let name_of = |p: &Value| Some((p["id"].as_str()?.to_string(), p["name"].as_str()?.to_string()));
    let members = list("packages")?
        .iter()
        .filter(|p| own.contains(&p["id"]))
        .filter_map(name_of)
        .collect();
    let top = workspace["workspace_root"]
        .as_str()
        .and_then(|r| r.strip_suffix(ws)?.strip_suffix('/'));
    let why = text(LOOKS_LEFT_OUT).map_err(unknown)?.trim().to_string();
    let look = |line: &str| {
        let name = line.split_whitespace().next()?.to_string();
        let for_windows = line.split_whitespace().any(|a| a == crate::clippy_forms::WINDOWS);
        Some(OneLook {
            system: if for_windows { WINDOWS } else { LINUX },
            left_out: (for_windows && !why.is_empty()).then(|| why.clone()),
            answer: text(&format!("{name}.json")).and_then(|t| Look::read(top, ws, &t)),
            name,
        })
    };
    let looks = text(LOOKS).map_err(unknown)?.lines().filter_map(look).collect();
    Ok(Said { members, looks })
}

/// The look, when it is an answer, red or green; else why it is none.
fn answer(look: &Result<Look, String>) -> Result<&Look, String> {
    let look = look.as_ref().map_err(String::clone)?;
    match look.ended_well {
        _ if !look.errors.is_empty() => Ok(look),
        None => Err("its answer stops before the end".into()),
        Some(false) => Err("cargo failed and named no finding".into()),
        Some(true) => Ok(look),
    }
}

/// The verdict of a job. A finding is red, whatever became of the rest; without one every part that was to be looked at must have its answer.
fn judge(asked: &[Asked], errors: &Found, job: &JobOutcome) -> Verdict {
    if !errors.is_empty() {
        return Verdict::Red;
    }
    let open = asked.iter().find_map(|a| match &a.answer {
        Answer::LookedAt | Answer::LookedAtInPart | Answer::NotLookedAt(_) => None,
        Answer::NotReached(why) => Some(format!("{}: {why}", a.what())),
    });
    match (open, job) {
        (Some(why), _) => Verdict::NotMeasured(why),
        (None, JobOutcome::Passed) => Verdict::Green,
        (None, other) => Verdict::NotMeasured(format!("the looks found nothing, and the job didn't end well ({other:?})")),
    }
}

/// Reads the run that the server has just told of, as soon as its job has ended.
///
/// # Errors
/// The server could not be asked, or the job has ended and its results can't be read yet.
pub(super) fn reading(client: &mut Client, info: &RunInfo, req: &Request) -> Result<Reading<ClippyReport>, String> {
    let run = info.id;
    let mut report = Box::new(ClippyReport {
        run,
        job_url: None,
        job_error: None,
        head: info.head_sha.clone(),
        tool: None,
        asked: Vec::new(),
        errors: Found::new(),
        warnings: Found::new(),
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
    let said = results.and_then(|zip| said_in(&zip, &req.workspace));
    report.asked = asked_for(&said, req);
    if let Ok(said) = &said {
        report.errors = found(&said.looks, |l| &l.errors);
        report.warnings = found(&said.looks, |l| &l.warnings);
    }
    report.verdict = judge(&report.asked, &report.errors, &job.outcome);
    report.job_url = Some(job.html_url.clone()).filter(|u| !u.is_empty());
    report.tool = log.as_deref().and_then(tool_line);
    report.job_error = (job.outcome == JobOutcome::Failed)
        .then(|| crate::ci_runs::step_log::first_error(log.as_deref(), job.failed_spans.first()).to_string());
    Ok(Reading::Over(report))
}

impl Asked {
    /// Its system, look and packages, in words.
    fn what(&self) -> String {
        let form = self.form.as_deref().map_or(String::new(), |f| format!(", {f}"));
        format!("{}{form}: {}", self.system, self.packages)
    }

    /// Its line in the head of the report.
    fn line(&self) -> String {
        match &self.answer {
            Answer::LookedAt => format!("looked at      {}", self.what()),
            Answer::LookedAtInPart => format!("looked at      {} (perhaps without its tests)", self.what()),
            Answer::NotReached(why) => format!("not reached    {} ({why})", self.what()),
            Answer::NotLookedAt(why) => format!("not looked at  {} ({why})", self.what()),
        }
    }
}

impl ClippyReport {
    /// The text lines: what was asked for with its answers, then each finding with its place first, then the verdict.
    pub fn text(&self) -> String {
        let mut out = vec![format!("run {}: log {}", self.run, self.job_url.as_deref().unwrap_or("not there"))];
        out.push(format!("tool: {}", self.tool.as_deref().unwrap_or("not named in the log")));
        out.extend(self.asked.iter().map(Asked::line));
        for (f, origin) in self.errors.iter().chain(&self.warnings) {
            let origin = origin.as_ref().map_or(String::new(), |o| format!("  ({o})"));
            out.push(format!("\n{}{origin}\n{}", f.at.as_deref().unwrap_or("(no place)"), f.text));
        }
        out.push(String::new());
        out.extend(self.job_error.as_ref().map(|e| format!("job failed: {e}")));
        out.push(match &self.verdict {
            // Never "clean": the code for macOS is not looked at here.
            Verdict::Green => format!(
                "verdict: nothing found in what was looked at, {} warnings. It counts for no push and no landing",
                self.warnings.len()
            ),
            Verdict::Red => format!(
                "verdict: red, {} errors and {} warnings. There can be more: what needs a package with an error is not looked at. Next step: repair these and \
                 look again",
                self.errors.len(),
                self.warnings.len()
            ),
            Verdict::NotMeasured(why) => format!("verdict: not measured: {why}"),
        });
        out.join("\n")
    }

    /// The JSON data.
    pub fn data(&self, req: &Request, tool: &Tool) -> Value {
        let list = |all: &Found| {
            let one = |(f, origin): (&Finding, &Option<String>)| json!({"at": f.at, "text": f.text, "origin": origin});
            all.iter().map(one).collect::<Vec<_>>()
        };
        let asked = self.asked.iter().map(|a| {
            let (answer, why) = match &a.answer {
                Answer::LookedAt => ("looked at", None),
                Answer::LookedAtInPart => ("looked at, perhaps without its tests", None),
                Answer::NotReached(why) => ("not reached", Some(why)),
                Answer::NotLookedAt(why) => ("not looked at", Some(why)),
            };
            json!({"system": a.system, "look": a.form, "packages": a.packages, "answer": answer, "why": why})
        });
        json!({
            "run": self.run,
            "job_url": self.job_url,
            "job_error": self.job_error,
            "head": self.head,
            "tool": self.tool,
            "asked": asked.collect::<Vec<_>>(),
            "errors": list(&self.errors),
            "warnings": list(&self.warnings),
            "results": ARTIFACT,
            "verdict": match &self.verdict {
                Verdict::Green => json!("green"),
                Verdict::Red => json!("red"),
                Verdict::NotMeasured(why) => json!({"not_measured": why}),
            },
            "request": {"os": req.os.input(), "workspace": req.workspace, "packages": req.clippy.as_ref().map(Packages::to_string),
                "ref": req.git_ref, "tool": tool.to_string()},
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

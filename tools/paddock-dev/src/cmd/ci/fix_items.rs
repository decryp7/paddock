// ci-runs-reader: ci fix-items: the command over the runs client, moved from ci_runs/mod.rs
use crate::ci_runs::client::Client;
use crate::ci_runs::{SERVER, fix_items, nightly_hold, nightly_of, token, verdict};
use crate::cmd::{Flow, Io};
use crate::wait::CurlHttp;
use paddock_cli::{CliError, Exit, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 400;

/// Records the fix items of a run that is green with fix items (FLAKY tests of crates and apps the change did not reach, ER-12) in
/// docs/lessons.md, once whatever the number of calls: the call a landing makes on the landed commit, the queue's or an
/// integrator's by hand. Exit 0 recorded or already recorded (or nothing to record on a plain green), 5 red or partial, 6 not measured.
/// With `--nightly`: one fix item per red job of the newest scheduled nightly on main (or `--run`), with its first error.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The workflow file whose runs are read (`ci.yml`).
    #[arg(long, required_unless_present = "nightly", conflicts_with = "nightly")]
    workflow: Option<String>,
    /// The full 40-hex commit id that landed.
    #[arg(long, required_unless_present = "nightly", conflicts_with = "nightly")]
    sha: Option<String>,
    /// File the red jobs of the newest finished scheduled nightly on main instead (user decision 359): one fix item per red job.
    #[arg(long)]
    nightly: bool,
    /// With `--nightly`: this nightly run instead of the newest.
    #[arg(long, requires = "nightly")]
    run: Option<u64>,
    /// The checkout whose docs/lessons.md is written (default: the current folder).
    #[arg(long)]
    root: Option<std::path::PathBuf>,
    /// The repository.
    #[arg(long, default_value = crate::ci_server::REPO)]
    repo: String,
    /// The Gitea server.
    #[arg(long, default_value = SERVER)]
    server: String,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(execute(&args))
}

/// `ci fix-items`: records the fix items of the landing verdict ([`verdict::verdict_landing_at`], the reader `ci landing-held` and the
/// queue use: a landed commit is decided by a landing run, never a complete one) on `--sha` in `docs/lessons.md` ([`fix_items::record`]). It writes
/// those fix items and nothing else (user decision 406). A plain green has none; a red or partial verdict or one that is not measured is
/// reported with its exit code and writes nothing.
fn execute(a: &Args) -> Result<Report, CliError> {
    if a.nightly {
        return nightly_fix_items(a);
    }
    let (Some(workflow), Some(sha)) = (a.workflow.as_deref(), a.sha.as_deref()) else {
        return Err(CliError::usage("--workflow and --sha are needed (or --nightly)."));
    };
    if sha.len() != 40 || !sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(CliError::usage(format!("--sha {sha:?} is not a full 40-hex commit id."))
            .with_hint("Pass the whole sha (`git rev-parse HEAD`)."));
    }
    let root = a
        .root
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")));
    let v = match token() {
        Err(_) => verdict::Verdict::NotMeasured("GITEA_TOKEN is not set, so the runs cannot be read".into()),
        Ok(token) => {
            let mut http = CurlHttp;
            let mut client = Client::new(&mut http, &a.server, &a.repo, &token);
            verdict::verdict_landing_at(&mut client, workflow, sha, &root)
        }
    };
    record_landing(&root, workflow, sha, v)
}

/// What `ci fix-items` records for the landing verdict `v` of `sha`, in the checkout at `root`: the fix items of a green one with fix
/// items, and nothing else (user decision 406: the gates-register review dates are `./dev gates review-ahead --file`, a land-train step
/// of its own; ER-45).
fn record_landing(root: &std::path::Path, workflow: &str, sha: &str, v: verdict::Verdict) -> Result<Report, CliError> {
    match v {
        verdict::Verdict::GreenWithFixItems { run, items } => {
            let done = fix_items::record(root, workflow, run, sha, &items).map_err(|e| {
                CliError::failure(format!("the fix items of run {run} could not be recorded: {e}"))
                    .with_hint("Run it in a checkout of the repository (--root).")
            })?;
            let text = match done {
                fix_items::Recorded::Added => format!("{} fix item(s) of run {run} added to {}", items.len(), crate::registers::LESSONS),
                fix_items::Recorded::Already => {
                    format!(
                        "the {} fix item(s) of run {run} are in {} already",
                        items.len(),
                        crate::registers::LESSONS
                    )
                }
            };
            Ok(Report::new(
                serde_json::json!({"run": run, "items": items.len(), "recorded": done == fix_items::Recorded::Added}),
                text,
            ))
        }
        verdict::Verdict::Green { run } => Ok(Report::new(
            serde_json::json!({"run": run, "items": 0}),
            format!("run {run} is plain green: no fix items"),
        )),
        verdict::Verdict::Red { reason, .. } => {
            Ok(Report::new(serde_json::json!({"verdict": "red"}), format!("not recorded: {reason}")).with_exit(Exit::Findings))
        }
        verdict::Verdict::NotMeasured(why) => {
            Ok(Report::new(serde_json::json!({"verdict": "not_measured"}), format!("not recorded: {why}")).with_exit(Exit::NotMeasured))
        }
    }
}

/// The nightly's fix items plus the register entries due within a week (user decision 505): the dates are filed first and whatever the
/// nightly says, once per entry and date ([`crate::gates::review_ahead::file`]), so a green or unreadable nightly still files them. A
/// register that cannot be read is `not measured`, never nothing.
fn nightly_with_dates(
    root: &std::path::Path,
    today: crate::gates::register::Date,
    n: Result<nightly_hold::Nightly, Report>,
) -> Result<Report, CliError> {
    let dates = crate::gates::review_ahead::file(root, today);
    let mut report = match n {
        Err(r) => r,
        Ok(n) => nightly_report(root, n)?,
    };
    match dates {
        Ok(k) => report
            .text
            .push_str(&format!("\n{k} review date(s) filed in {}", crate::registers::LESSONS)),
        Err(why) => {
            report.text.push_str(&format!("\nreview dates not measured: {why}"));
            if report.exit == Exit::Ok {
                report.exit = Exit::NotMeasured;
            }
        }
    }
    Ok(report)
}

/// `ci fix-items --nightly`: one fix item per red job of the nightly, with its first error, in the lessons file, once per run and job.
fn nightly_fix_items(a: &Args) -> Result<Report, CliError> {
    let root = a
        .root
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")));
    nightly_with_dates(&root, crate::gates::register::Date::today(), nightly_of(a.run, &a.server, &a.repo))
}

/// The fix items of one nightly: a fix item per red job, once per run and job.
fn nightly_report(root: &std::path::Path, n: nightly_hold::Nightly) -> Result<Report, CliError> {
    if n.red.is_empty() {
        return Ok(Report::new(
            serde_json::json!({"run": n.run, "items": 0}),
            format!("nightly run {} is green: no fix items", n.run),
        ));
    }
    let file = root.join(crate::registers::LESSONS);
    let text = std::fs::read_to_string(&file).map_err(|e| {
        CliError::failure(format!("{} cannot be read: {e}", file.display())).with_hint("Run it in a checkout of the repository (--root).")
    })?;
    let added = match nightly_hold::add_to_lessons(&text, &n) {
        Some(updated) => {
            std::fs::write(&file, updated).map_err(|e| CliError::failure(format!("{} cannot be written: {e}", file.display())))?;
            true
        }
        None => false,
    };
    let lines: Vec<String> = n.red.iter().map(|j| format!("  {}: {}", j.job, j.error)).collect();
    Ok(Report::new(
        serde_json::json!({"run": n.run, "items": n.red.len(), "recorded": added}),
        format!(
            "{} fix item(s) of nightly run {} {} {}:\n{}",
            n.red.len(),
            n.run,
            if added { "added to" } else { "are in" },
            crate::registers::LESSONS,
            lines.join("\n")
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ci_runs::{green, verdict};

    /// `ci fix-items` records only the FLAKY fix items of a green landing (user decision 406, ER-45): never the gates-register review
    /// dates, which `./dev gates review-ahead --file` files as a land-train step of its own, and nothing for a red or not-measured
    /// verdict. Each case starts from a register with a date near its end, so a filing would show.
    /// User decision 505: the nightly fix items also file the register entries due within a week, once per entry and date, also when the
    /// nightly is green or cannot be read. Positive control: with no entry near, the lessons file is untouched.
    #[test]
    fn the_nightly_fix_items_file_the_review_dates_due_within_a_week() {
        let near = crate::gates::register::Date::parse("2026-12-07").unwrap();
        let far = crate::gates::register::Date::parse("2026-12-05").unwrap();
        let checkout = || {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(dir.path().join("docs")).unwrap();
            std::fs::write(dir.path().join(crate::registers::LESSONS), "# Lessons\n").unwrap();
            std::fs::write(
                dir.path().join(crate::gates::review_ahead::REGISTER),
                crate::gates::review_ahead::NEAR_REGISTER,
            )
            .unwrap();
            dir
        };
        let green = || {
            Ok(crate::ci_runs::nightly_hold::Nightly {
                run: 1,
                sha: "a".repeat(40),
                red: vec![],
            })
        };
        let lessons = |dir: &tempfile::TempDir| std::fs::read_to_string(dir.path().join(crate::registers::LESSONS)).unwrap();
        let dir = checkout();
        let r = nightly_with_dates(dir.path(), near, green()).unwrap();
        assert!(
            lessons(&dir).contains("`[[not_gated]] C06` review_by 2026-12-13"),
            "{}",
            lessons(&dir)
        );
        assert!(r.text.contains("1 review date(s) filed"), "{}", r.text);
        let again = nightly_with_dates(dir.path(), near, green()).unwrap();
        assert!(again.text.contains("0 review date(s) filed"), "once, not per night: {}", again.text);
        // an unreadable nightly still files the dates and stays not measured
        let dir = checkout();
        let unread = Report::new(serde_json::json!({"verdict": "not_measured"}), "no token".to_string()).with_exit(Exit::NotMeasured);
        let r = nightly_with_dates(dir.path(), near, Err(unread)).unwrap();
        assert!(
            lessons(&dir).contains("review_by 2026-12-13") && r.text.contains("no token"),
            "{}",
            r.text
        );
        // control: eight days ahead files nothing
        let dir = checkout();
        nightly_with_dates(dir.path(), far, green()).unwrap();
        assert_eq!(lessons(&dir), "# Lessons\n");
    }

    #[test]
    fn fix_items_writes_only_the_fix_items_of_a_green_landing() {
        let sha = "b3c254a2d0000000000000000000000000000000";
        let checkout = || {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(dir.path().join("docs")).unwrap();
            std::fs::write(dir.path().join(crate::registers::LESSONS), "# Lessons\n").unwrap();
            std::fs::write(
                dir.path().join(crate::gates::review_ahead::REGISTER),
                crate::gates::review_ahead::NEAR_REGISTER,
            )
            .unwrap();
            dir
        };
        let lessons = |dir: &tempfile::TempDir| std::fs::read_to_string(dir.path().join(crate::registers::LESSONS)).unwrap();
        for v in [
            verdict::Verdict::Red {
                run: Some(10272),
                reason: "job x failed".into(),
            },
            verdict::Verdict::NotMeasured("the run list cannot be read".into()),
            verdict::Verdict::Green { run: 10272 },
        ] {
            let dir = checkout();
            let shown = format!("{v:?}");
            record_landing(dir.path(), "ci.yml", sha, v).unwrap();
            assert_eq!(lessons(&dir), "# Lessons\n", "{shown} wrote to the lessons file");
        }
        // Positive control: a green landing with fix items records them, and only them.
        let dir = checkout();
        let item = green::FixItem {
            job: "crate (windows-latest)".into(),
            job_id: 44761,
            test: "paddock-chromium::it real_browser::a_test".into(),
            url: "https://gitea.invalid/example/paddock/actions/runs/10272/jobs/44761".into(),
        };
        record_landing(
            dir.path(),
            "ci.yml",
            sha,
            verdict::Verdict::GreenWithFixItems {
                run: 10272,
                items: vec![item],
            },
        )
        .unwrap();
        let text = lessons(&dir);
        assert!(text.contains("real_browser::a_test"), "the fix item is recorded: {text}");
        assert!(!text.contains("review_by"), "a review date was filed: {text}");
    }
}

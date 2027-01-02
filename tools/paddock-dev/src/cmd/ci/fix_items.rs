// ci-runs-reader: ci fix-items: the command over the runs client, moved from ci_runs/mod.rs
use crate::ci_runs::client::Client;
use crate::ci_runs::{SERVER, fix_items, nightly_hold, nightly_of, report_only, token, verdict};
use crate::cmd::{Flow, Io};
use crate::wait::CurlHttp;
use paddock_cli::{CliError, Exit, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 400;

/// Records the fix items of a run that is green with fix items (FLAKY tests of crates and apps the change did not reach, ER-12) in
/// docs/lessons.md, once whatever the number of calls: the call a landing makes on the landed commit, or a
/// person's by hand. Exit 0 recorded or already recorded (or nothing to record on a plain green), 5 red or partial, 6 not measured.
/// With `--nightly`: one fix item per red job of the newest scheduled nightly on main (or `--run`), with its first error. With `--weekly`:
/// the same for this week's scheduled runs of weekly-apps.yml and debrief.yml; exit 6 when one of them tested nothing.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The workflow file whose runs are read (`ci.yml`).
    #[arg(long, required_unless_present_any = ["nightly", "weekly", "markers"], conflicts_with_all = ["nightly", "weekly", "markers"])]
    workflow: Option<String>,
    /// The full 40-hex commit id that landed.
    #[arg(long, required_unless_present_any = ["nightly", "weekly", "markers"], conflicts_with_all = ["nightly", "weekly", "markers"])]
    sha: Option<String>,
    /// File the red jobs of the newest finished scheduled nightly on main instead (user decision 359): one fix item per red job.
    #[arg(long)]
    nightly: bool,
    /// File the red jobs of this week's scheduled runs of the inactive apps on main instead (decision 892 of 2026-12-22): it finds them itself.
    #[arg(long, conflicts_with_all = ["nightly", "run"])]
    weekly: bool,
    /// Only name the report-only markers past their end, one `::warning::` each, whatever the last night said (decision 932 of 2026-12-23): what
    /// the nightly's `audit` job runs as a step, in a checkout nobody keeps, so it writes nothing. A late marker is a fix item and never makes a
    /// night red (exit 0). Exit 6 when a file could not be read.
    #[arg(long, conflicts_with_all = ["nightly", "weekly", "run", "note"])]
    markers: bool,
    /// With `--nightly`: this nightly (or weekly) run instead of the newest. With `--sha`: the counting run of the landing, which alone decides (a newer
    /// run of the same commit, such as the push to main, never stands in its way; user decision 758).
    #[arg(long)]
    run: Option<u64>,
    /// File the items as a note in the one file outside every worktree ([`fix_items::note_path`]) instead of docs/lessons.md, so the
    /// checkout stays clean: what a landing does. The next fix branch copies the bullets into the lessons file and removes the file.
    #[arg(long, conflicts_with_all = ["nightly", "weekly"])]
    note: bool,
    /// The checkout whose docs/lessons.md is written (default: the one the current folder is in).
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
    if a.weekly {
        return weekly_fix_items(a);
    }
    if a.markers {
        return Ok(late_markers(&root_of(a)?, today()?));
    }
    let (Some(workflow), Some(sha)) = (a.workflow.as_deref(), a.sha.as_deref()) else {
        return Err(CliError::usage(
            "--workflow and --sha are needed (or --nightly, --weekly or --markers).",
        ));
    };
    if sha.len() != 40 || !sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(CliError::usage(format!("--sha {sha:?} is not a full 40-hex commit id."))
            .with_hint("Pass the whole sha (`git rev-parse HEAD`)."));
    }
    let root = root_of(a)?;
    let v = match token() {
        Err(e) => verdict::Verdict::NotMeasured(crate::ci_runs::no_token(&e)),
        Ok(token) => {
            let mut http = CurlHttp;
            let mut client = Client::new(&mut http, &a.server, &a.repo, &token);
            match a.run {
                Some(run) => verdict::verdict_landing_of_run(&mut client, workflow, sha, run, &root),
                None => verdict::verdict_landing_at(&mut client, workflow, sha, &root),
            }
        }
    };
    record_landing(&root, workflow, sha, v, a.note)
}

/// What `ci fix-items` records for the landing verdict `v` of `sha`, in the checkout at `root`: the fix items of a green one with fix
/// items, and nothing else (the register has no review dates any more, user decision 526; ER-45).
fn record_landing(root: &std::path::Path, workflow: &str, sha: &str, v: verdict::Verdict, note: bool) -> Result<Report, CliError> {
    match v {
        verdict::Verdict::GreenWithFixItems { run, items } => {
            let file = fix_items::note_path(root);
            let done = if note {
                fix_items::record_note(&file, workflow, run, sha, &items)
            } else {
                fix_items::record(root, workflow, run, sha, &items)
            }
            .map_err(|e| {
                CliError::failure(format!("the fix items of run {run} could not be recorded: {e}"))
                    .with_hint("Run it in a checkout of the repository (--root).")
            })?;
            if note {
                let tests: Vec<String> = items
                    .iter()
                    .map(|i| format!("  {} (job {}, {})", i.test, i.job_id, i.job))
                    .collect();
                let text = format!(
                    "{} fix item(s) of run {run} {} {}:\n{}\nNext: the next fix branch copies these bullets into {} and removes the file; the landing worktree was not touched.",
                    items.len(),
                    if done == fix_items::Recorded::Added {
                        "noted in"
                    } else {
                        "are noted in"
                    },
                    file.display(),
                    tests.join("\n"),
                    crate::registers::LESSONS
                );
                return Ok(Report::new(
                    serde_json::json!({"run": run, "items": items.len(), "recorded": done == fix_items::Recorded::Added, "note": file.display().to_string()}),
                    text,
                ));
            }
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

/// `ci fix-items --nightly`: one fix item per red job of the nightly, with its first error, in the lessons file, once per run and job.
fn nightly_fix_items(a: &Args) -> Result<Report, CliError> {
    let root = root_of(a)?;
    file_night(&root, nightly_of(a.run, &a.server, &a.repo), today()?)
}

/// Files what `night` found, and whatever it says each report-only marker past its end (decision 932 of 2026-12-23), so nothing waits unseen.
fn file_night(root: &std::path::Path, night: Result<nightly_hold::Nightly, Report>, today: jiff::civil::Date) -> Result<Report, CliError> {
    let scan = report_only::scan(root);
    let markers = file_overdue_markers(root, &scan, today);
    let report = match night {
        Ok(n) => file_red_jobs(root, &n),
        Err(r) => Ok(r),
    }?;
    Ok(with_markers(report, &markers, scan.bad.is_empty()))
}

/// The nightly's report with the lines of the markers. When they are not `whole`, a report that was fine is not measured.
fn with_markers(report: Report, markers: &[String], whole: bool) -> Report {
    let exit = if report.exit == Exit::Ok && !whole {
        Exit::NotMeasured
    } else {
        report.exit
    };
    let text = std::iter::once(&report.text)
        .chain(markers)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("\n");
    Report { text, exit, ..report }
}

/// The report-only markers past their end ([`crate::ci_runs::report_only::overdue`]) as fix items in the lessons file of `root`, once each:
/// the lines to print, none when none is late and all was read. It says "filed" only when the write was made, "already filed" only when the
/// file holds them, and "NOT filed" with the cause when the lessons file cannot be read or written (ER-33: a failed write is no filing).
fn file_overdue_markers(root: &std::path::Path, scan: &report_only::Scan, today: jiff::civil::Date) -> Vec<String> {
    let mut lines = not_read(scan);
    let late = report_only::overdue(&scan.markers, today);
    if late.is_empty() {
        return lines;
    }
    let file = root.join(crate::registers::LESSONS);
    let state = match std::fs::read_to_string(&file) {
        Err(e) => format!("NOT filed: {} cannot be read ({e})", file.display()),
        Ok(text) => match report_only::add_to_lessons(&text, &late, today) {
            None => "already filed".to_string(),
            Some(updated) => match std::fs::write(&file, updated) {
                Ok(()) => "filed as fix items".to_string(),
                Err(e) => format!("NOT filed: {} cannot be written ({e})", file.display()),
            },
        },
    };
    lines.push(format!(
        "{} report-only marker(s) past their end ({state}): {}",
        late.len(),
        late.iter().map(|m| format!("{}:{}", m.file, m.line)).collect::<Vec<_>>().join(", ")
    ));
    lines
}

/// One warning for each place whose markers are not known.
fn not_read(scan: &report_only::Scan) -> Vec<String> {
    let line = |why: &String| format!("::warning::a report-only marker is not known: {why}");
    scan.bad.iter().map(line).collect()
}

fn today() -> Result<jiff::civil::Date, CliError> {
    let today = crate::check::today_utc();
    today
        .parse()
        .map_err(|e| CliError::failure(format!("Today's date {today:?} cannot be read: {e}.")))
}

/// `ci fix-items --markers`: one `::warning::` per marker past its end, exit 0 (a late marker is a fix item, never a red night, so it holds no
/// landing). Markers that could not be read are named and make it not measured (6). It reads the tree and writes nothing.
fn late_markers(root: &std::path::Path, today: jiff::civil::Date) -> Report {
    let scan = report_only::scan(root);
    let late = report_only::overdue(&scan.markers, today);
    let mut lines = not_read(&scan);
    lines.extend(
        late.iter()
            .map(|m| format!("::warning::{}:{}: report-only marker past its end: {}", m.file, m.line, m.reason)),
    );
    let whole = scan.bad.is_empty();
    lines.push(format!(
        "{}{} report-only marker(s) in {} files below {}, {} past their end",
        if whole { "" } else { "not measured: " },
        scan.markers.len(),
        scan.files,
        root.display(),
        late.len()
    ));
    let data = serde_json::json!({"markers": scan.markers.len(), "late": late.len(), "files": scan.files, "not_read": scan.bad});
    Report::new(data, lines.join("\n")).with_exit(if whole { Exit::Ok } else { Exit::NotMeasured })
}

/// `ci fix-items --weekly`: the same for this week's runs of the inactive apps.
fn weekly_fix_items(a: &Args) -> Result<Report, CliError> {
    let token = token()?;
    let mut http = CurlHttp;
    let mut client = Client::new(&mut http, &a.server, &a.repo, &token);
    let now_ms = crate::ci_runs::time::now_secs() as f64 * 1000.0;
    file_weeklies(&root_of(a)?, nightly_hold::latest_weekly(&mut client, now_ms))
}

/// Files the red jobs of each weekly run that tested something and names each that did not; one that did not makes the whole answer not
/// measured, so a week in which nothing ran never reads green (ER-33).
fn file_weeklies(root: &std::path::Path, weeklies: Vec<(&str, Result<nightly_hold::Nightly, String>)>) -> Result<Report, CliError> {
    let (mut data, mut lines, mut exit) = (Vec::new(), Vec::new(), Exit::Ok);
    for (workflow, read) in weeklies {
        match read {
            Ok(n) => {
                let r = file_red_jobs(root, &n)?;
                if !n.not_tested.is_empty() {
                    exit = Exit::NotMeasured;
                }
                data.push(serde_json::json!({"workflow": workflow, "result": r.data}));
                lines.push(format!("{workflow}: {}", r.text));
            }
            Err(why) => {
                exit = Exit::NotMeasured;
                data.push(serde_json::json!({"workflow": workflow, "result": {"verdict": "not_measured", "why": why}}));
                lines.push(format!("{workflow}: not measured, never green (ER-33): {why}"));
            }
        }
    }
    Ok(Report::new(serde_json::json!({"weekly": data}), lines.join("\n")).with_exit(exit))
}

/// The checkout whose lessons file is written.
fn root_of(a: &Args) -> Result<std::path::PathBuf, CliError> {
    crate::repo_root::repo_root(a.root.as_deref())
}

/// One fix item per red job of `n` in the lessons file of `root` ([`red_jobs`]); a run that did not test all it was meant to names each part
/// and is not measured, with red jobs or without (ER-33).
fn file_red_jobs(root: &std::path::Path, n: &nightly_hold::Nightly) -> Result<Report, CliError> {
    if n.not_tested.is_empty() {
        return red_jobs(root, n);
    }
    let gaps = format!(
        "{} is not measured, never green (ER-33), for: {}",
        n.name(),
        n.not_tested.join("; ")
    );
    let mut data = serde_json::json!({"run": n.run, "items": 0});
    let mut text = gaps;
    if !n.red.is_empty() {
        let r = red_jobs(root, n)?;
        (data, text) = (r.data, format!("{}\n{text}", r.text));
    }
    data["not_tested"] = serde_json::json!(n.not_tested);
    Ok(Report::new(data, text).with_exit(Exit::NotMeasured))
}

/// One fix item per red job of `n` in the lessons file of `root`, once per run and job.
fn red_jobs(root: &std::path::Path, n: &nightly_hold::Nightly) -> Result<Report, CliError> {
    if n.red.is_empty() {
        return Ok(Report::new(
            serde_json::json!({"run": n.run, "items": 0}),
            format!("{} is green: no fix items", n.name()),
        ));
    }
    let file = root.join(crate::registers::LESSONS);
    let text = std::fs::read_to_string(&file).map_err(|e| {
        CliError::failure(format!("{} cannot be read: {e}", file.display())).with_hint("Run it in a checkout of the repository (--root).")
    })?;
    let added = match nightly_hold::add_to_lessons(&text, n) {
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
            "{} fix item(s) of {} {} {}:\n{}",
            n.red.len(),
            n.name(),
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

    /// `ci fix-items` records only the FLAKY fix items of a green landing (ER-45), and nothing for a red or not-measured verdict.
    #[test]
    fn fix_items_writes_only_the_fix_items_of_a_green_landing() {
        let sha = "b3c254a2d0000000000000000000000000000000";
        let checkout = || {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(dir.path().join("docs")).unwrap();
            std::fs::write(dir.path().join(crate::registers::LESSONS), "# Lessons\n").unwrap();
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
            record_landing(dir.path(), "ci.yml", sha, v, false).unwrap();
            assert_eq!(lessons(&dir), "# Lessons\n", "{shown} wrote to the lessons file");
        }
        // Positive control: a green landing with fix items records them, and only them.
        let dir = checkout();
        let item = green::FixItem {
            job: "crate (windows-latest)".into(),
            job_id: 44761,
            test: "paddock-chromium::it real_browser::a_test".into(),
            url: "https://gitea.invalid/example/paddock/actions/runs/10272/jobs/44761".into(),
            measured: String::new(),
        };
        record_landing(
            dir.path(),
            "ci.yml",
            sha,
            verdict::Verdict::GreenWithFixItems {
                run: 10272,
                items: vec![item],
            },
            false,
        )
        .unwrap();
        let text = lessons(&dir);
        assert!(text.contains("real_browser::a_test"), "the fix item is recorded: {text}");
    }

    /// `ci fix-items --weekly` files what the week found and is not measured as a whole while one workflow tested nothing; both green is green.
    #[test]
    fn a_weekly_answer_files_the_reds_and_is_not_measured_while_a_workflow_tested_nothing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("docs")).unwrap();
        let lessons = dir.path().join(crate::registers::LESSONS);
        std::fs::write(&lessons, "# Lessons\n").unwrap();
        let week = |workflow: &str, red: Vec<nightly_hold::RedJob>| nightly_hold::Nightly {
            workflow: workflow.into(),
            run: 20,
            sha: "b3c254a2d0000000000000000000000000000000".into(),
            red,
            not_tested: Vec::new(),
            created_ms: None,
            app_red: std::collections::BTreeMap::new(),
        };
        let red = nightly_hold::RedJob {
            job: "Dyno / app dyno (macos-latest)".into(),
            error: "boom".into(),
        };
        let r = file_weeklies(
            dir.path(),
            vec![
                (nightly_hold::WEEKLY_APPS, Ok(week(nightly_hold::WEEKLY_APPS, vec![red]))),
                ("debrief.yml", Err("run 10 ran no test job".into())),
            ],
        )
        .unwrap();
        assert_eq!(r.exit, Exit::NotMeasured, "{}", r.text);
        assert!(
            r.text.contains("debrief.yml: not measured") && !r.text.contains("green: no fix items"),
            "{}",
            r.text
        );
        assert!(
            std::fs::read_to_string(&lessons)
                .unwrap()
                .contains("Dyno / app dyno (macos-latest)")
        );
        let green = |w: &'static str| (w, Ok(week(w, Vec::new())));
        // An app of a green run that no leg tested is named, and the answer is not measured.
        let mut part = week(nightly_hold::WEEKLY_APPS, Vec::new());
        part.not_tested = vec!["dyno: no plan of the run selected a leg of it".into()];
        let r = file_weeklies(dir.path(), vec![(nightly_hold::WEEKLY_APPS, Ok(part)), green("debrief.yml")]).unwrap();
        assert_eq!(r.exit, Exit::NotMeasured, "{}", r.text);
        assert!(
            r.text.contains("dyno: no plan") && r.text.matches("is green").count() == 1,
            "{}",
            r.text
        );
        let r = file_weeklies(dir.path(), nightly_hold::WEEKLIES.map(green).into()).unwrap();
        assert_eq!((r.exit, r.text.matches("is green").count()), (Exit::Ok, 2), "{}", r.text);
    }

    /// A landing's fix items go to the note outside every worktree: the lessons file and the checkout stay untouched (a real git
    /// repository, whose `git status` is the witness), the report says where the note is and what to do with it, and a second call adds
    /// nothing.
    #[test]
    fn a_landing_notes_its_fix_items_outside_the_worktree_and_leaves_it_clean() {
        let sha = "b3c254a2d0000000000000000000000000000000";
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let out = crate::git_env::git().args(args).current_dir(dir.path()).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap()
        };
        git(&["init", "-q"]);
        std::fs::create_dir_all(dir.path().join("docs")).unwrap();
        std::fs::write(dir.path().join(crate::registers::LESSONS), "# Lessons\n").unwrap();
        git(&["add", "-A"]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "chore: base",
        ]);
        let items = || {
            vec![green::FixItem {
                job: "crate (windows-latest)".into(),
                job_id: 44761,
                test: "paddock-chromium::it real_browser::a_test".into(),
                url: "https://gitea.invalid/example/paddock/actions/runs/10272/jobs/44761".into(),
                measured: String::new(),
            }]
        };
        let v = || verdict::Verdict::GreenWithFixItems {
            run: 10272,
            items: items(),
        };
        let report = record_landing(dir.path(), "ci.yml", sha, v(), true).unwrap();
        assert_eq!(git(&["status", "--porcelain"]), "", "the worktree is clean");
        assert_eq!(
            std::fs::read_to_string(dir.path().join(crate::registers::LESSONS)).unwrap(),
            "# Lessons\n"
        );
        let note = fix_items::note_path(dir.path());
        assert!(
            !note.starts_with(dir.path().join("docs")) && !note.components().any(|c| c.as_os_str() == "docs"),
            "{note:?}"
        );
        let text = std::fs::read_to_string(&note).unwrap();
        for want in [
            "run 10272",
            "paddock-chromium::it real_browser::a_test",
            "job 44761",
            "crate (windows-latest)",
        ] {
            assert!(text.contains(want), "the note lacks {want}: {text}");
        }
        // The report's own text and data, never its Debug form: Debug doubles every backslash, so a Windows path would never match.
        let where_ = note.display().to_string();
        assert!(
            report.text.contains(&where_) && report.text.contains("copies these bullets"),
            "{}",
            report.text
        );
        assert_eq!(report.data["note"].as_str(), Some(where_.as_str()), "{}", report.data);
        // Once: the same run again writes nothing more.
        record_landing(dir.path(), "ci.yml", sha, v(), true).unwrap();
        assert_eq!(std::fs::read_to_string(&note).unwrap(), text);
        // A green with no fix items and a red one write no note.
        let other = tempfile::tempdir().unwrap();
        record_landing(other.path(), "ci.yml", sha, verdict::Verdict::Green { run: 1 }, true).unwrap();
        assert!(!fix_items::note_path(other.path()).try_exists().unwrap());
    }

    /// A tree whose one marker ended in 2020 (always past, no clock needed).
    fn tree_with_late_marker() -> tempfile::TempDir {
        tree_of(&report_only::SCAN)
    }

    /// The same with only the folders `there` of those that are read, and the marker's own.
    fn tree_of(there: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for scanned in there {
            std::fs::create_dir_all(dir.path().join(scanned)).unwrap();
        }
        let src = dir.path().join("tools/paddock-dev/src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("x.rs"),
            "// report-only: since 2020-01-01 until 2020-01-05 -- a test marker\nconst MODE: u8 = 0;\n",
        )
        .unwrap();
        dir
    }

    #[test]
    fn a_late_marker_is_not_called_filed_when_the_lessons_file_cannot_take_it_and_is_when_it_does() {
        let dir = tree_with_late_marker();
        // The lessons path is a folder: it can be neither read nor written.
        std::fs::create_dir_all(dir.path().join(crate::registers::LESSONS)).unwrap();
        let file = |root: &std::path::Path| file_overdue_markers(root, &report_only::scan(root), today().unwrap()).join("\n");
        let said = file(dir.path());
        assert!(
            said.contains("NOT filed") && !said.contains("filed as fix items") && !said.contains("already filed"),
            "{said}"
        );
        // Positive control: a readable lessons file takes it once, and says "already filed" the second time.
        let ok = tree_with_late_marker();
        std::fs::create_dir_all(ok.path().join("docs")).unwrap();
        std::fs::write(ok.path().join(crate::registers::LESSONS), "# Lessons\n\n").unwrap();
        assert!(file(ok.path()).contains("filed as fix items"));
        assert!(file(ok.path()).contains("already filed"));
    }

    #[test]
    fn markers_mode_names_each_late_marker_as_a_warning_and_writes_nothing() {
        let dir = tree_with_late_marker();
        let r = late_markers(dir.path(), today().unwrap());
        assert!(
            r.text
                .starts_with("::warning::tools/paddock-dev/src/x.rs:1: report-only marker past its end"),
            "{}",
            r.text
        );
        assert_eq!((&r.data["late"], r.exit), (&serde_json::json!(1), Exit::Ok));
        assert!(!dir.path().join("docs").try_exists().unwrap(), "it writes nothing");
        // Positive control: a tree with no late marker is exit 0.
        std::fs::write(dir.path().join("tools/paddock-dev/src/x.rs"), "const MODE: u8 = 0;\n").unwrap();
        let none = late_markers(dir.path(), today().unwrap());
        assert_eq!((&none.data["late"], none.exit), (&serde_json::json!(0), Exit::Ok));
        assert!(none.text.starts_with("0 report-only marker(s) in 1 files"), "{}", none.text);
    }

    /// "None past its end" is an answer only when all was read. A folder that is no checkout has none of the files.
    #[test]
    fn markers_that_could_not_be_read_are_not_measured_and_named() {
        let dir = tree_of(&["conformance/src/checks"]);
        // No UTF-8, so it can't be read as text on any system.
        std::fs::write(dir.path().join("conformance/src/checks/x.mjs"), [0xff, 0xfe]).unwrap();
        let r = late_markers(dir.path(), today().unwrap());
        assert_eq!(r.exit, Exit::NotMeasured, "{}", r.text);
        for said in [
            "::warning::a report-only marker is not known: crates: there is no such folder",
            "::warning::a report-only marker is not known: conformance/src/checks/x.mjs: it cannot be read",
            "x.rs:1: report-only marker past its end",
            "not measured: 1 report-only marker(s)",
        ] {
            assert!(r.text.contains(said), "{said} in {}", r.text);
        }
    }

    /// The nightly's answer names the same places and is not measured then, whatever the night was.
    #[test]
    fn a_night_names_the_markers_that_could_not_be_read() {
        let night = |red: Vec<nightly_hold::RedJob>| nightly_hold::Nightly {
            workflow: nightly_hold::NIGHTLY.into(),
            run: 20,
            sha: "b3c254a2d0000000000000000000000000000000".into(),
            red,
            not_tested: Vec::new(),
            created_ms: None,
            app_red: std::collections::BTreeMap::new(),
        };
        let red = nightly_hold::RedJob {
            job: "crates".into(),
            error: "boom".into(),
        };
        let lost = || Report::new(serde_json::json!({}), "no night could be read").with_exit(Exit::NotMeasured);
        let go = |there: &[&str], night: Result<nightly_hold::Nightly, Report>| {
            let dir = tree_of(there);
            std::fs::create_dir_all(dir.path().join("docs")).unwrap();
            std::fs::write(dir.path().join(crate::registers::LESSONS), "# Lessons\n").unwrap();
            file_night(dir.path(), night, today().unwrap()).unwrap()
        };
        let gap = "::warning::a report-only marker is not known: crates: there is no such folder";
        let some = &["conformance/src/checks"][..];
        for night in [Ok(night(Vec::new())), Ok(night(vec![red])), Err(lost())] {
            let r = go(some, night);
            assert_eq!(r.exit, Exit::NotMeasured, "{}", r.text);
            assert!(r.text.contains(gap) && r.text.contains("filed as fix items"), "{}", r.text);
        }
        let whole = go(&report_only::SCAN, Ok(night(Vec::new())));
        assert_eq!(whole.exit, Exit::Ok, "the control: {}", whole.text);
        assert!(
            !whole.text.contains(gap) && whole.text.contains("filed as fix items"),
            "{}",
            whole.text
        );
    }
}

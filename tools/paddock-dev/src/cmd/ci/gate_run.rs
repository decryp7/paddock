// ci-runs-reader: ci gate-run: the rows of a remote gate job, with the in-job yield watcher
use crate::ci_runs::client::Client;
use crate::ci_runs::gate_job::{self, RowSpec, Runner, Running};
use crate::ci_runs::remote_rows;
use crate::cmd::{Flow, Io};
use crate::wait::CurlHttp;
use paddock_cli::{CliError, Exit, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 550;

/// The body of `gate-rows.yml`: runs each row's `ci test-cache run` (the command the local `tests <ws>` row builds) one after another,
/// asks every `--poll` seconds whether a train, landing or nightly run goes first and, when one does, stops the running row through its
/// own handle and ends it and the rest `not measured`. Prints one verdict line per row ([`gate_job::verdict_line`]) for the driver to
/// read from the job's log. Exit 0 only when every row passed.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The rows, a JSON list of `{id, workspace, filter}` ([`gate_job::parse_rows`]).
    #[arg(long)]
    rows: String,
    /// Seconds between asks whether a run goes first (default: `docs/gate-rows.toml`, `yield_poll_s`).
    #[arg(long)]
    poll: Option<u32>,
    /// Report every row `not measured: yielded to <this>` without running anything (the workflow's yield step said a run goes first).
    #[arg(long, value_name = "WHY")]
    yielded: Option<String>,
    /// The dispatch id of this run (default: GATE_DISPATCH_ID, set by the workflow from its `dispatch_id` input): every verdict line carries
    /// it, so the driver reads only the lines of the run it started ([`gate_job::parse_log`]).
    #[arg(long)]
    dispatch_id: Option<String>,
    /// This job's own run id (default: GITHUB_RUN_ID).
    #[arg(long)]
    run_id: Option<u64>,
    /// The repository (default: GITHUB_REPOSITORY, then decryp7/paddock).
    #[arg(long)]
    repo: Option<String>,
    /// The Gitea server (default: GITHUB_SERVER_URL, then the family's).
    #[arg(long)]
    server: Option<String>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(execute(&args))
}

/// The facts of an ended row command: its exit, the file the tests record "could not look" in ([`paddock_env::not_measured`], read by the
/// local executor's own reader [`crate::pre_push::exec::unmeasured_by_file`]) and its whole output.
fn ended_from(code: Option<i32>, not_measured_file: &std::path::Path, output: &str) -> gate_job::Ended {
    let unmeasured = if code == Some(0) {
        crate::pre_push::exec::unmeasured_by_file(not_measured_file).map(|(reason, _)| reason)
    } else {
        None
    };
    let flaky_only = matches!(code, Some(c) if c != 0 && c != gate_job::NOT_MEASURED_EXIT)
        && crate::nextest_log::read(output).is_ok_and(|n| n.explains_failure_by_flaky_only());
    gate_job::Ended {
        code,
        unmeasured,
        flaky_only,
    }
}

/// The arguments of a row's `ci test-cache run`: the push gate's own builder ([`crate::pre_push::gates::test_cache_command`]) with the
/// app's `nextestConfig` read from its contract in `root`, so the job runs the command the local row builds.
fn row_args(root: &std::path::Path, row: &RowSpec) -> Vec<String> {
    let cfg = crate::pre_push::nextest_config_of(root, &row.workspace);
    crate::pre_push::gates::test_cache_command(&row.workspace, None, cfg.as_deref(), &row.filter)
}

/// A row's command, a child of this job held by its handle. Its output goes on to the job's log and is kept, so the job reads FLAKY-only
/// failures from it ([`gate_job::ended_from`]); its tests record "could not look" in `not_measured`.
struct Child {
    child: std::process::Child,
    not_measured: std::path::PathBuf,
    output: std::sync::Arc<std::sync::Mutex<String>>,
    pumps: Vec<std::thread::JoinHandle<()>>,
}

/// Copies `from` to `to` and keeps what it copied.
fn pump(
    mut from: impl std::io::Read + Send + 'static,
    mut to: impl std::io::Write + Send + 'static,
    keep: std::sync::Arc<std::sync::Mutex<String>>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        while let Ok(n) = from.read(&mut buf) {
            if n == 0 {
                break;
            }
            let _ = to.write_all(&buf[..n]);
            let _ = to.flush();
            if let Ok(mut k) = keep.lock() {
                k.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
        }
    })
}

impl Running for Child {
    fn poll(&mut self) -> Option<gate_job::Ended> {
        let code = self.child.try_wait().ok().flatten().map(|s| s.code())?;
        for p in self.pumps.drain(..) {
            let _ = p.join();
        }
        let out = self.output.lock().map(|o| o.clone()).unwrap_or_default();
        Some(ended_from(code, &self.not_measured, &out))
    }
    fn stop(&mut self) {
        if let Some(id) = paddock_proc::ProcessId::of(self.child.id()) {
            let _ = paddock_proc::terminate(id, std::time::Duration::from_secs(20));
        }
        let _ = self.child.wait();
        for p in self.pumps.drain(..) {
            let _ = p.join();
        }
    }
}

struct Real<'a> {
    client: Client<'a>,
    own: u64,
    /// The checkout (the apps' contracts name their nextest configuration).
    root: std::path::PathBuf,
    /// A folder this job owns: one not-measured file per row (ER-51).
    scratch: tempfile::TempDir,
}

impl Runner for Real<'_> {
    fn yield_now(&mut self) -> Result<Option<String>, String> {
        let runs = gate_job::unfinished(&mut self.client)?;
        Ok(gate_job::yield_to(&runs, self.own).map(|r| format!("run {} ({}, {})", r.id, r.workflow(), r.event)))
    }
    fn start(&mut self, row: &RowSpec) -> Result<Box<dyn Running>, String> {
        let exe = crate::tool_cache::self_exe().map_err(|e| e.to_string())?;
        let file = self.scratch.path().join(format!(
            "{}.{}",
            row.id.replace(|c: char| !c.is_ascii_alphanumeric(), "-"),
            paddock_env::not_measured::FILE_NAME
        ));
        let _ = std::fs::remove_file(&file);
        let mut cmd = paddock_proc::command(exe);
        cmd.args(row_args(&self.root, row))
            .env(paddock_env::not_measured::VAR, &file)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| e.to_string())?;
        let output = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let mut pumps = Vec::new();
        if let Some(o) = child.stdout.take() {
            pumps.push(pump(o, std::io::stdout(), output.clone()));
        }
        if let Some(e) = child.stderr.take() {
            pumps.push(pump(e, std::io::stderr(), output.clone()));
        }
        Ok(Box::new(Child {
            child,
            not_measured: file,
            output,
            pumps,
        }))
    }
    fn tick(&mut self) {
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}

fn execute(a: &Args) -> Result<Report, CliError> {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let dispatch_id = a.dispatch_id.clone().or_else(|| env("GATE_DISPATCH_ID")).ok_or_else(|| {
        CliError::usage("no dispatch id: the verdict lines could not be tied to their run")
            .with_hint("Pass --dispatch-id, or set GATE_DISPATCH_ID.")
    })?;
    let rows = gate_job::parse_rows(&a.rows).map_err(|e| CliError::usage(e).with_hint("Run `./dev ci gate-run --help`."))?;
    if let Some(why) = &a.yielded {
        let lines: Vec<String> = rows
            .iter()
            .map(|r| gate_job::verdict_line(&dispatch_id, &r.id, &remote_rows::Verdict::NotMeasured(format!("yielded to {why}"))))
            .collect();
        return Ok(Report::new(
            serde_json::json!({"rows": rows.len(), "yielded": true}),
            lines.join("\n"),
        ));
    }
    let poll = match a.poll {
        Some(p) => p,
        None => {
            let root = std::env::current_dir()
                .ok()
                .and_then(|d| crate::ci_runs::find_root(&d))
                .unwrap_or_default();
            crate::ci_runs::gate_config::GateConfig::read(&root)
                .map(|c| u32::try_from(c.yield_poll_s).unwrap_or(30))
                .map_err(|e| CliError::failure(e).with_hint("Pass --poll <seconds>, or run it inside a checkout."))?
        }
    };
    let own = a.run_id.or_else(|| env("GITHUB_RUN_ID").and_then(|v| v.parse().ok())).unwrap_or(0);
    let server = crate::ci_server::resolve(a.server.clone(), &env).map_err(CliError::failure)?;
    let repo = a
        .repo
        .clone()
        .or_else(|| env("GITHUB_REPOSITORY"))
        .unwrap_or_else(|| crate::ci_server::REPO.into());
    let token = env("PLAN_TOKEN").or_else(|| env("GITEA_TOKEN")).unwrap_or_default();
    let mut http = CurlHttp;
    let root = std::env::current_dir()
        .ok()
        .and_then(|d| crate::ci_runs::find_root(&d))
        .ok_or_else(|| CliError::failure("not inside a checkout").with_hint("Run `ci gate-run` in the checked-out repository."))?;
    let scratch = tempfile::Builder::new()
        .prefix(".gate-run-")
        .tempdir_in(&root)
        .map_err(|e| CliError::failure(format!("cannot make a scratch folder in {}: {e}", root.display())))?;
    let mut real = Real {
        client: Client::new(&mut http, &server, &repo, &token),
        own,
        root,
        scratch,
    };
    let verdicts = gate_job::run_rows(&rows, &mut real, poll.max(1));
    let mut lines = Vec::new();
    for (id, v) in &verdicts {
        lines.push(gate_job::verdict_line(&dispatch_id, id, v));
    }
    let all = verdicts.iter().all(|(_, v)| matches!(v, remote_rows::Verdict::Passed));
    let none_failed = verdicts.iter().all(|(_, v)| !matches!(v, remote_rows::Verdict::Failed(_)));
    let exit = if all {
        Exit::Ok
    } else if none_failed {
        Exit::NotMeasured
    } else {
        Exit::Findings
    };
    Ok(Report::new(serde_json::json!({"rows": verdicts.len()}), lines.join("\n")).with_exit(exit))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ci_runs::gate_job::verdict_of;
    use crate::ci_runs::remote_rows::Verdict;

    fn temp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn a_row_runs_the_command_the_local_row_builds_with_the_apps_nextest_config() {
        let d = temp();
        let app = d.path().join("apps/x");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("paddock.ci.json"), r#"{"nextestConfig":"apps/x/.config/nextest.toml"}"#).unwrap();
        let row = RowSpec {
            id: "tests apps/x/app/src-tauri".into(),
            workspace: "apps/x/app/src-tauri".into(),
            filter: "package(=a)".into(),
        };
        let want =
            crate::pre_push::gates::test_cache_command("apps/x/app/src-tauri", None, Some("apps/x/.config/nextest.toml"), "package(=a)");
        assert_eq!(row_args(d.path(), &row), want);
        assert!(want.iter().any(|a| a == "--nextest-config"), "{want:?}");
        // A workspace with no contract gets no config argument.
        let plain = RowSpec {
            workspace: "crates".into(),
            ..row
        };
        assert!(!row_args(d.path(), &plain).iter().any(|a| a == "--nextest-config"));
    }

    #[test]
    fn positive_control_a_test_that_recorded_not_measured_in_a_passing_run_is_not_a_pass() {
        let d = temp();
        let file = d.path().join("nm.jsonl");
        let rec = paddock_env::not_measured::Record {
            test: "t::needs_a_browser".into(),
            package: "p".into(),
            reason: "no browser".into(),
            next: "install it".into(),
            // A CI runner's row stays strict: a browser test that did not run there ran nowhere (`exec::unmeasured_by_file`).
            group: "real-browser".into(),
        };
        std::fs::write(&file, format!("{}\n", rec.line())).unwrap();
        let e = ended_from(Some(0), &file, "");
        assert!(
            matches!(verdict_of(&e), Verdict::NotMeasured(w) if w.contains("p t::needs_a_browser")),
            "{e:?}"
        );
        // The control: the same exit with no record is a pass, and an absent file is a clean read.
        assert_eq!(verdict_of(&ended_from(Some(0), &d.path().join("absent"), "")), Verdict::Passed);
    }

    #[test]
    fn a_not_measured_file_that_cannot_be_read_is_not_a_pass() {
        let d = temp();
        // A directory where the file should be: it exists and cannot be read.
        let e = ended_from(Some(0), d.path(), "");
        assert!(
            matches!(verdict_of(&e), Verdict::NotMeasured(w) if w.contains("cannot be read")),
            "{e:?}"
        );
    }

    #[test]
    fn a_failure_of_flaky_tests_alone_is_not_measured_so_the_graded_local_row_decides_and_a_real_failure_stays_failed() {
        let d = temp();
        let none = d.path().join("absent");
        let flaky = crate::nextest_log::flaky_only_log("nxflaky", "t::flaky_once");
        assert!(matches!(verdict_of(&ended_from(Some(100), &none, &flaky)), Verdict::NotMeasured(_)));
        let real = flaky.replace(
            "PASS [   0.063s] (1/2) nxflaky t::passes",
            "FAIL [   0.063s] (1/2) nxflaky t::passes",
        );
        assert_ne!(real, flaky);
        assert!(matches!(verdict_of(&ended_from(Some(100), &none, &real)), Verdict::Failed(_)));
        assert!(matches!(
            verdict_of(&ended_from(Some(101), &none, "no nextest run here")),
            Verdict::Failed(_)
        ));
    }
}

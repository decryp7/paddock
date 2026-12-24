//! The `dev-tool-prebuild` job of ci.yml (ADR 0126, decision 1 and 6): a Windows job at the start of the run that
//! builds `./dev` for the hash the Windows legs will ask for, so the one Windows build overlaps the plan job instead of following it.
//! It must never hold a leg back: no `needs`, nothing needs it, never on a tag, a release run or a push to `main`, and its first
//! steps are the legs' own, so it computes the same hash, in the same folder, under the same host build lock.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_ci_config::expr::{Tri, Val, condition};
use paddock_ci_config::yaml::{Node, parse};
use std::path::{Path, PathBuf};

const JOB: &str = "dev-tool-prebuild";
/// The step that builds the tool (it runs the legs' `build-jobs` step through the kit): everything before it must be the legs' own first
/// steps.
const KIT_RUN: &str = "conformance/ci/kit.sh build-jobs 1";

fn root() -> PathBuf {
    crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap())
}

fn ci_text() -> String {
    std::fs::read_to_string(root().join(".gitea/workflows/ci.yml"))
        .unwrap()
        .replace("\r\n", "\n")
}

/// The `run:` text of the prebuild job's build step, as ci.yml has it.
fn prebuild_step_text() -> String {
    let doc = parse(&ci_text()).unwrap();
    let job = doc.get("jobs").and_then(|j| j.get(JOB)).expect("the job");
    job.get("steps")
        .map(Node::items)
        .unwrap_or_default()
        .iter()
        .filter_map(|s| s.get_text("run"))
        .find(|r| r.contains(KIT_RUN))
        .expect("the step that runs the kit's build-jobs")
        .to_string()
}

/// What a step is, without the keys that may differ on purpose (`if`, `id`, `continue-on-error`): the legs choose by OS, the prebuild
/// is Windows only.
const GIT_PRIVATE: &str = "./.gitea/actions/git-private";

fn signature(step: &Node) -> String {
    let mut parts = Vec::new();
    for key in ["name", "uses", "run", "shell", "working-directory"] {
        if let Some(t) = step.get_text(key) {
            parts.push(format!("{key}={t}"));
        }
    }
    if let Some(w) = step.get("with") {
        for (k, v) in w.entries() {
            // The one difference the legs may have: the prebuild job holds the publish token, so its private Git is its own copy (`scope: job`).
            if k == "scope" && step.get_text("uses") == Some(GIT_PRIVATE) {
                continue;
            }
            parts.push(format!("with.{k}={}", v.text().unwrap_or("")));
        }
    }
    parts.join("\n")
}

/// The steps of a job that run on Windows: a step the job restricts to Linux is not one of them.
fn windows_steps(job: &Node) -> Vec<&Node> {
    job.get("steps")
        .map(Node::items)
        .unwrap_or_default()
        .iter()
        .filter(|s| !s.get_text("if").is_some_and(|c| c.contains("runner.os == 'Linux'")))
        .collect()
}

/// Whether the job runs for a ref, with `inputs.release` set or not (a workflow_dispatch has no such input).
fn runs(cond: &str, git_ref: &str, release: bool) -> Tri {
    let lookup = |name: &str| match name {
        "github.ref" => Val::Str(git_ref.to_string()),
        "inputs.release" => {
            if release {
                Val::Bool(true)
            } else {
                Val::Null
            }
        }
        _ => Val::Unknown,
    };
    condition(cond, &lookup).0
}

/// Everything the contract demands, as findings (empty: it holds). Run on the real file and, as positive controls (ER-33), on copies
/// with each demand broken.
fn findings(ci: &str) -> Vec<String> {
    let doc = parse(ci).unwrap();
    let jobs = doc.get("jobs").unwrap();
    let mut out = Vec::new();
    let Some(job) = jobs.get(JOB) else {
        return vec![format!("ci.yml has no job {JOB}")];
    };
    if job.get_text("runs-on") != Some("windows-latest") {
        out.push("the job runs on windows-latest only".to_string());
    }
    if job.get_text("continue-on-error") != Some("true") {
        out.push(
            "the job must have `continue-on-error: true`: the job model reads it as optional, so no run waits for or expects it"
                .to_string(),
        );
    }
    if job.get("needs").is_some() {
        out.push("the job has `needs`: it would start after the plan job, which is the wait it exists to hide".to_string());
    }
    for (id, other) in jobs.entries() {
        let needs = other.get("needs");
        let named = needs.is_some_and(|n| n.text() == Some(JOB) || n.items().iter().any(|i| i.text() == Some(JOB)));
        if named {
            out.push(format!("job {id} needs {JOB}: a queued or failed prebuild would hold it back"));
        }
    }
    match job.get_text("if") {
        None => out.push("the job has no `if`: it would run on a tag, a release run and a push to main".to_string()),
        Some(c) => {
            if runs(c, "refs/heads/main", false) != Tri::No {
                out.push("the job runs on a push to main (dev-tool.yml serves main)".to_string());
            }
            if runs(c, "refs/tags/v1.0.0", false) != Tri::No {
                out.push("the job runs on a tag".to_string());
            }
            if runs(c, "refs/heads/train/2026-11-29-a", true) != Tri::No {
                out.push("the job runs on a release run".to_string());
            }
            for r in ["refs/heads/train/2026-11-29-a", "refs/heads/feature/x"] {
                if runs(c, r, false) != Tri::Yes {
                    out.push(format!("the job does not run on {r}"));
                }
            }
        }
    }
    // Its steps before the script step are the first steps of the legs that build the tool on Windows.
    let steps = windows_steps(job);
    let at = steps.iter().position(|s| s.get_text("run").is_some_and(|r| r.contains(KIT_RUN)));
    match at {
        None => out.push(format!("no step runs `{KIT_RUN}`")),
        Some(at) => {
            // The one step the legs do not repeat is the job's own temp folder: their `build-jobs` action starts with it (run 11070: Git
            // bash's /tmp, the runner user's shared temp folder, vanished in the middle of the script step and `mktemp` failed).
            const OWN_TEMP: &str = "./.gitea/actions/job-tmpdir";
            let temp_steps = steps[..at].iter().filter(|s| s.get_text("uses") == Some(OWN_TEMP)).count();
            if temp_steps != 1 {
                out.push(format!(
                    "the job must use {OWN_TEMP} exactly once before the script step (it has {temp_steps}): the script makes temp files"
                ));
            }
            let scope = steps[..at]
                .iter()
                .find(|s| s.get_text("uses") == Some(GIT_PRIVATE))
                .and_then(|s| s.get("with"))
                .and_then(|w| w.get_text("scope"));
            if scope != Some("job") {
                out.push(format!("the job holds the publish token: its {GIT_PRIVATE} step needs `scope: job` (a copy no other job can write), not {scope:?}"));
            }
            let mine: Vec<String> = steps[..at]
                .iter()
                .filter(|s| s.get_text("uses") != Some(OWN_TEMP))
                .map(|s| signature(s))
                .collect();
            if mine.is_empty() {
                out.push("the job has no steps before the script step".to_string());
            }
            for leg in ["paddock-dev", "crate"] {
                let leg_steps = windows_steps(jobs.get(leg).unwrap());
                let theirs: Vec<String> = leg_steps.iter().take(mine.len()).map(|s| signature(s)).collect();
                if mine != theirs {
                    out.push(format!(
                        "the steps before the script step differ from the first steps of the {leg} leg"
                    ));
                }
            }
            // The CI tier's publish step (ADR 0126, decision 2): after the script step, only on a landing run (the role step's output, `./dev ci role`), holding the
            // write token in its own `env:` and nowhere else.
            let publish = steps[at + 1..]
                .iter()
                .find(|s| s.get_text("run").is_some_and(|r| r.contains("dev-tool-publish.sh --ci-tier")));
            match publish {
                None => out.push("no step after the script step publishes to the CI tier (`dev-tool-publish.sh --ci-tier`)".to_string()),
                Some(p) => {
                    if !p.get_text("if").is_some_and(|c| c.contains("steps.role.outputs.role == 'landing'")) {
                        out.push("the publish step must run only on a landing run (`steps.role.outputs.role == 'landing'`)".to_string());
                    }
                    if !steps[at + 1..]
                        .iter()
                        .any(|s| s.get_text("id") == Some("role") && s.get_text("run") == Some("./dev ci role"))
                    {
                        out.push("no step `id: role` runs `./dev ci role` after the script step: the role is `./dev`'s to say".to_string());
                    }
                    if p.get("env").and_then(|e| e.get_text("CI_PUBLISH_TOKEN")) != Some("${{ secrets.DEV_TOOL_CI_PUBLISH_TOKEN }}") {
                        out.push(
                            "the publish step must pass `CI_PUBLISH_TOKEN: ${{ secrets.DEV_TOOL_CI_PUBLISH_TOKEN }}` in its own env"
                                .to_string(),
                        );
                    }
                    if p.get_text("continue-on-error").is_some() {
                        out.push("the publish step has no `continue-on-error`: the script never fails, and a step that may fail on purpose makes the script report-only in the gate register (C100)".to_string());
                    }
                }
            }
            if ci.matches("DEV_TOOL_CI_PUBLISH_TOKEN").count() != 1 {
                out.push("DEV_TOOL_CI_PUBLISH_TOKEN must be named exactly once in ci.yml, in the publish step".to_string());
            }
            // The script step runs what the legs' `build-jobs` action runs, and the action itself is not used here: a step that may
            // fail on purpose (`continue-on-error`) makes every action it uses report-only in the gate register (C100).
            if steps.iter().any(|s| s.get_text("uses") == Some("./.gitea/actions/build-jobs")) {
                out.push(
                    "the job must not use the build-jobs action (its failure would fail the job); the script runs `kit.sh build-jobs`"
                        .to_string(),
                );
            }
        }
    }
    out
}

#[test]
fn the_real_ci_yml_holds_the_prebuild_contract() {
    let f = findings(&ci_text());
    assert!(f.is_empty(), "{f:#?}");
}

/// The script runs the step the legs' `build-jobs` action runs (so it computes the same hash, in the same folder, under the same lock),
/// both read from their files: when the action's step changes, this fails until the script follows.
#[test]
fn the_script_runs_the_step_the_legs_build_jobs_action_runs() {
    let action = std::fs::read_to_string(root().join(".gitea/actions/build-jobs/action.yml")).unwrap();
    let doc = parse(&action.replace("\r\n", "\n")).unwrap();
    let runs: Vec<&str> = doc
        .get("runs")
        .and_then(|r| r.get("steps"))
        .map(Node::items)
        .unwrap_or_default()
        .iter()
        .filter_map(|s| s.get_text("run"))
        .collect();
    assert!(
        runs.iter().any(|r| r.contains("kit.sh\" build-jobs") && r.contains("\"$SPLIT\"")),
        "the build-jobs action no longer runs `kit.sh build-jobs \"$SPLIT\"` (the script follows it): {runs:?}"
    );
    let step = prebuild_step_text();
    assert!(
        step.contains(KIT_RUN),
        "the prebuild step runs the kit's build-jobs with the action's default split"
    );
}

#[test]
fn a_prebuild_job_that_would_hold_a_leg_back_or_run_where_it_must_not_is_seen() {
    let ci = ci_text();
    assert!(
        !ci.is_empty() && ci.contains(&format!("\n  {JOB}:\n")),
        "the control starts from the real job"
    );
    let job_line = format!("\n  {JOB}:\n");
    let broken = |what: &str, edit: &dyn Fn(&str) -> String| {
        let text = edit(&ci);
        assert_ne!(text, ci, "the control edit {what} changed nothing");
        let f = findings(&text);
        assert!(!f.is_empty(), "a copy of ci.yml where {what} is not seen");
    };
    broken("the job needs the plan job", &|t| {
        t.replacen(&job_line, &format!("{job_line}    needs: [plan]\n"), 1)
    });
    broken("a leg needs the job", &|t| {
        t.replacen(
            "  paddock-dev:\n    name: paddock-dev (${{ matrix.os }}${{ matrix.part_label }})\n    needs: [plan]",
            &format!("  paddock-dev:\n    name: paddock-dev (${{{{ matrix.os }}}}${{{{ matrix.part_label }}}})\n    needs: [plan, {JOB}]"),
            1,
        )
    });
    broken("the job also runs on a push to main", &|t| {
        t.replace("github.ref != 'refs/heads/main' && ", "")
    });
    broken("the job also runs on a tag", &|t| {
        t.replace("!startsWith(github.ref, 'refs/tags/') && ", "")
    });
    broken("the job also runs on a release run", &|t| {
        t.replace(" && inputs.release != true", "")
    });
    broken("the job runs on another OS", &|t| {
        let at = t.find(&job_line).unwrap();
        let (a, b) = t.split_at(at);
        format!("{a}{}", b.replacen("runs-on: windows-latest", "runs-on: macos-latest", 1))
    });
    broken("the job's sparse checkout differs from the legs'", &|t| {
        let at = t.find(&job_line).unwrap();
        let (a, b) = t.split_at(at);
        format!("{a}{}", b.replacen("            .cargo\n", "", 1))
    });
    broken("the job does not run the Git bash step", &|t| {
        let at = t.find(&job_line).unwrap();
        let (a, b) = t.split_at(at);
        format!(
            "{a}{}",
            b.replacen(
                "      - uses: ./.gitea/actions/git-private",
                "      - uses: ./.gitea/actions/other-action",
                1
            )
        )
    });
    broken("the job holds the publish token and shares its private Git with other jobs", &|t| {
        let at = t.find(&job_line).unwrap();
        let (a, b) = t.split_at(at);
        format!("{a}{}", b.replacen("scope: job", "scope: kept", 1))
    });
    broken("the job is not optional", &|t| {
        t.replace(
            "    continue-on-error: true\n    runs-on: windows-latest\n",
            "    runs-on: windows-latest\n",
        )
    });
    broken("the job has no publish step", &|t| {
        t.replace("dev-tool-publish.sh --ci-tier", "dev-tool-other.sh")
    });
    broken("the publish step runs on every ref", &|t| {
        t.replace("        if: ${{ !cancelled() && steps.role.outputs.role == 'landing' }}\n", "")
    });
    broken("the publish step may fail on purpose", &|t| {
        t.replace(
            "        if: ${{ !cancelled() && steps.role.outputs.role == 'landing' }}\n",
            "        if: ${{ !cancelled() && steps.role.outputs.role == 'landing' }}\n        continue-on-error: true\n",
        )
    });
    broken("the token is passed to the whole job", &|t| {
        t.replacen(
            "      DEVKIT_RECORD: ''\n",
            "      DEVKIT_RECORD: ''\n      CI_PUBLISH_TOKEN: ${{ secrets.DEV_TOOL_CI_PUBLISH_TOKEN }}\n",
            1,
        )
    });
    broken("the job has no temp folder of its own before the script step", &|t| {
        t.replacen("      - uses: ./.gitea/actions/job-tmpdir\n\n", "", 1)
    });
    broken("the job uses the build-jobs action, whose failure would fail it", &|t| {
        t.replace(
            "      - name: Build ./dev for this tree's hash (never fails the job)\n",
            "      - uses: ./.gitea/actions/build-jobs\n      - name: Build ./dev for this tree's hash (never fails the job)\n",
        )
    });
}

/// The job model (ADR 0123) sees the job and reads no leg as waiting for it: the job runs for the `paddock-dev` project by choice
/// (`[ci.jobs]`), and the scope a plan declares expects no job of that name, so a prebuild that is skipped, cancelled or never
/// scheduled leaves the run complete (`check_ran` only reads the jobs the scope line expects).
#[test]
fn the_job_model_knows_the_job_and_the_scope_never_expects_it() {
    let declared = paddock_ci_config::jobs::Declared {
        projects: paddock_dev::repo_inputs::load_ci_jobs(&root()).unwrap(),
        ..Default::default()
    };
    let m = paddock_ci_config::jobs::model(&ci_text(), &declared).unwrap_or_else(|p| panic!("ci.yml models: {p:#?}"));
    let job = m.job(JOB).expect("the model has the job");
    assert!(job.needs.is_empty(), "no needs");
    assert!(!job.projects.is_empty(), "the job runs for a project by choice");
    let plan: serde_json::Value = serde_json::json!({"paddockDev": true, "crates": true, "ui": true, "conformance": true});
    let os: Vec<String> = paddock_dev::plan_ci::OS_LEGS.iter().map(|o| o.to_string()).collect();
    let scope = paddock_dev::run_scope::scope_of(&m, &plan, &[], true, &os, &[]);
    assert!(
        !scope.jobs.iter().any(|j| j.starts_with(JOB)),
        "a plan never expects the prebuild: {:?}",
        scope.jobs
    );
    assert!(
        scope.jobs.contains("paddock-dev@windows-latest"),
        "a positive control: the Windows leg is expected"
    );
}

#[cfg(unix)]
mod script {
    //! The prebuild step's own text from ci.yml, run with stand-ins for `./dev` and the kit: ends 0 whatever happens, says why, and
    //! prints one outcome line.
    use paddock_testkit::TestCommand;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    fn executable(path: &Path, body: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A stand-in for `./dev` in `dir`: records every call; `--wrapper-hash` prints `hash`, or fails like a broken checkout.
    fn stand_in(dir: &Path, hash: &str, fails: bool) -> PathBuf {
        let p = dir.join("dev");
        let log = dir.join("calls.log");
        let answer = if fails {
            "echo 'error: not a git repository' >&2; exit 101".to_string()
        } else {
            format!("printf '%s\\nclean\\n' '{hash}'")
        };
        let body = format!(
            "#!/bin/sh\necho \"$*\" >>'{log}'\ncase \"$*\" in\n  --wrapper-hash) {answer} ;;\nesac\n",
            log = log.display()
        );
        executable(&p, &body);
        p
    }

    /// A stand-in for the kit (`conformance/ci/kit.sh` in `dir`): records that it was asked for `build-jobs 1`, writes the launcher's
    /// messages to standard error and ends with `rc`.
    fn kit(dir: &Path, says: &str, rc: i32) -> PathBuf {
        let p = dir.join("conformance/ci/kit.sh");
        executable(
            &p,
            &format!(
                "echo \"kit $*\" >>'{}'\ncat >&2 <<'EOF'\n{says}\nEOF\nexit {rc}\n",
                dir.join("calls.log").display()
            ),
        );
        p
    }

    struct Out {
        status: std::process::ExitStatus,
        stdout: String,
        stderr: String,
        calls: String,
    }

    /// Runs the step as the runner does (`bash -e -o pipefail`, a file) in `dir`, where the stand-ins are.
    fn run(_dev: &Path, _kit: &Path, dir: &Path) -> Out {
        let summary = dir.join("summary.md");
        let step = dir.join("step.sh");
        std::fs::write(&step, super::prebuild_step_text()).unwrap();
        let o = TestCommand::new("bash")
            .args(["--noprofile", "--norc", "-e", "-o", "pipefail", "-x"])
            .arg(&step)
            .current_dir(dir)
            .env("GITHUB_STEP_SUMMARY", &summary)
            .output()
            .unwrap();
        Out {
            status: o.status,
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
            calls: std::fs::read_to_string(dir.join("calls.log")).unwrap_or_default(),
        }
    }

    fn last_line(o: &Out) -> String {
        o.stdout.lines().last().unwrap_or("").to_string()
    }

    const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn a_tool_that_is_there_ends_zero_with_one_outcome_line_naming_the_hash_and_where_it_came_from() {
        let d = tempfile::tempdir().unwrap();
        let dev = stand_in(d.path(), HASH, false);
        for (says, from, asks_wrapper) in [
            ("", "host folder", true),
            (
                &format!("dev: downloaded paddock-dev {HASH} for x86_64-pc-windows-msvc in 7 s, transport checks passed")[..],
                "downloaded",
                false,
            ),
            (
                &format!("dev: built paddock-dev {HASH} in 143 s (not downloaded).")[..],
                "built",
                false,
            ),
        ] {
            let o = run(&dev, &kit(d.path(), says, 0), d.path());
            assert!(o.status.success(), "{}\n{}", o.stdout, o.stderr);
            assert_eq!(
                last_line(&o).split(" (").next().unwrap(),
                format!("dev-tool-prebuild: ready {HASH} from {from}"),
                "{}",
                o.stdout
            );
            assert!(!o.stdout.contains("::warning::"), "{}", o.stdout);
            assert!(o.calls.contains("kit build-jobs 1"), "the legs' step ran: {}", o.calls);
            // The launcher's own line names the hash, so the tool is not started again (a ./dev call costs minutes on a busy host).
            assert_eq!(o.calls.contains("--wrapper-hash"), asks_wrapper, "{from}: {}", o.calls);
            assert!(
                !o.calls.contains("self hash"),
                "the build step already checked the tool: {}",
                o.calls
            );
            std::fs::remove_file(d.path().join("calls.log")).unwrap();
        }
        let summary = std::fs::read_to_string(d.path().join("summary.md")).unwrap();
        assert!(summary.contains(HASH), "{summary}");
    }

    #[test]
    fn a_checkout_the_wrapper_cannot_hash_is_a_warning_with_the_cause_and_the_next_step_never_a_red_job() {
        let d = tempfile::tempdir().unwrap();
        let dev = stand_in(d.path(), HASH, true);
        let o = run(&dev, &kit(d.path(), "", 0), d.path());
        assert!(o.status.success(), "the step never fails the job: {}\n{}", o.stdout, o.stderr);
        assert!(
            o.stdout.contains("::warning::dev-tool-prebuild:") && o.stdout.contains("exit 101") && o.stdout.contains("Next step:"),
            "{}",
            o.stdout
        );
        assert!(last_line(&o).starts_with("dev-tool-prebuild: failed:"), "{}", last_line(&o));
    }

    #[test]
    fn a_build_that_fails_is_a_warning_naming_the_error_and_is_not_tried_again() {
        let d = tempfile::tempdir().unwrap();
        let dev = stand_in(d.path(), HASH, false);
        let o = run(&dev, &kit(d.path(), "error[E0432]: unresolved import", 1), d.path());
        assert!(o.status.success(), "never fails the job");
        assert!(
            o.stdout.contains("::warning::dev-tool-prebuild:") && o.stdout.contains("E0432"),
            "{}",
            o.stdout
        );
        assert!(last_line(&o).starts_with("dev-tool-prebuild: failed:"), "{}", last_line(&o));
        assert_eq!(
            o.calls.matches("kit build-jobs").count(),
            1,
            "a second build would hold the Windows slot the legs need: {}",
            o.calls
        );
        assert!(
            !o.calls.contains("--wrapper-hash"),
            "the tool is not asked after a failed build: {}",
            o.calls
        );
    }
}

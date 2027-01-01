//! `ci step` with the real program: a recorded step has the exit code, the signal, the output and the end that it has without the launcher.
#![allow(clippy::unwrap_used)]

use paddock_run::programs::{Event, Fact, Id, Left, Line, Outcome, ReuseAnswer, Work, read};
use paddock_testkit::TestCommand;
use std::path::PathBuf;
use std::process::{ExitStatus, Output};

const SETTINGS: &str = include_str!("../../../../docs/runs.toml");

/// A checkout with the settings, and the folder a job writes into.
struct Job {
    dir: tempfile::TempDir,
}

impl Job {
    fn new() -> Job {
        let job = Job::with_broken_git();
        let made = TestCommand::new("git")
            .args(["init", "-q"])
            .current_dir(job.repo())
            .output()
            .unwrap();
        assert!(made.status.success(), "{}", text(&made.stderr));
        job
    }

    /// A checkout whose `.git` is empty: git cannot read it.
    fn with_broken_git() -> Job {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("repo/.git")).unwrap();
        std::fs::create_dir_all(dir.path().join("repo/docs")).unwrap();
        std::fs::write(dir.path().join("repo/docs/runs.toml"), SETTINGS).unwrap();
        Job { dir }
    }

    fn repo(&self) -> PathBuf {
        self.dir.path().join("repo")
    }

    fn records(&self) -> PathBuf {
        self.dir.path().join("temp/job-record")
    }

    /// `ci step <args>` as a CI job runs it, recorded or not.
    fn step(&self, recorded: bool, args: &[&str]) -> TestCommand {
        let mut c = self.ci(recorded);
        c.arg("step").args(args);
        c
    }

    fn ci(&self, recorded: bool) -> TestCommand {
        self.ci_of(crate::dev_bin::command(), recorded)
    }

    /// [`Job::ci`] with the command `c` that starts the tool.
    fn ci_of(&self, mut c: TestCommand, recorded: bool) -> TestCommand {
        c.arg("ci").current_dir(self.repo());
        c.env("GITHUB_JOB", "Quick checks").env("GITHUB_RUN_ID", "77");
        c.env("GITHUB_REF", "refs/heads/trial/x")
            .env("GITHUB_EVENT_NAME", "workflow_dispatch");
        c.env("RUNNER_TEMP", self.dir.path().join("temp"));
        if recorded {
            c.env("DEVKIT_RECORD", "1");
        } else {
            c.env_remove("DEVKIT_RECORD");
        }
        c
    }

    /// The steps of every record, each file whole.
    fn steps(&self) -> Vec<Vec<Line>> {
        self.run().parts().0.iter().map(|s| s.lines.clone()).collect()
    }

    /// The record of the job, all of it whole.
    fn run(&self) -> read::RunRecord {
        let trace = Id::new("ci-77-1-quick-checks").unwrap();
        let run = read::read_folder(&self.records(), &trace).unwrap();
        assert_eq!(run.parts().1, [""; 0]);
        for step in run.parts().0 {
            assert!(step.whole(), "{:?}", step.why);
        }
        run
    }
}

/// What a shell makes of an end.
fn shell_code(status: ExitStatus) -> i32 {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return 128 + signal;
    }
    status.code().unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn end_of(step: &[Line]) -> (Left, Outcome) {
    match &step.last().unwrap().event {
        Event::StepEnd(e) => (e.left, e.outcome),
        other => panic!("{other:?}"),
    }
}

#[test]
fn every_exit_code_is_the_commands_own() {
    let job = Job::new();
    let codes = [0, 1, 2, 101, 124, 126, 127, 130, 255];
    for code in codes {
        let script = format!("exit {code}");
        for recorded in [false, true] {
            let out = job.step(recorded, &["--", "bash", "-c", &script]).output().unwrap();
            assert_eq!(shell_code(out.status), code, "recorded {recorded}: {}", text(&out.stderr));
            assert!(out.stdout.is_empty() && out.stderr.is_empty(), "{out:?}");
        }
    }
    let ends: Vec<(Left, Outcome)> = job.steps().iter().map(|s| end_of(s)).collect();
    assert_eq!(ends.len(), codes.len(), "one record for each recorded step, none for the others");
    for code in codes {
        let outcome = if code == 0 { Outcome::Ok } else { Outcome::Failed };
        assert!(ends.contains(&(Left::Code(code), outcome)), "{code}: {ends:?}");
    }
}

/// A slow disk only takes longer, also when a test looks: here the file of the tools' facts answers 11 s after the step's end, longer than the
/// 10 s that a person waits. The disk of a runner stood still for 14 s (run 12858), and the test above met the message about it.
#[cfg(unix)]
#[test]
fn a_record_whose_disk_is_slow_is_whole_and_nothing_is_said() {
    let job = Job::new();
    let (slow, over) = (job.dir.path().join("slow"), job.dir.path().join("over"));
    let (file, ends) = (slow.clone(), over.clone());
    let disk = std::thread::spawn(move || {
        paddock_testkit::wait::wait_until("the step is over", || ends.try_exists().unwrap());
        let since = std::time::Instant::now();
        // conformance: expiry-under-test — within these 11 s the launcher must not give up its record
        paddock_testkit::wait::wait_until("the time that a person waits is over", || {
            // clock: data — how slow the disk is; a slow machine only makes it slower
            since.elapsed() > std::time::Duration::from_secs(11)
        });
        // Whoever reads it now finds its end; opened both ways, so that this ends too when the step has given up and nobody reads it.
        drop(std::fs::File::options().read(true).write(true).open(file).unwrap());
    });
    let facts = paddock_run::programs::FACTS_FILE_VAR;
    let script = format!(r#"rm -f "${facts}"; mkfifo "$0"; ln -s "$0" "${facts}"; touch "$1"; exit 3"#);
    let mut step = job.step(true, &["--", "sh", "-c", &script]);
    let out = step.args([&slow, &over]).output().unwrap();
    disk.join().unwrap();
    assert_eq!(out.status.code(), Some(3));
    assert!(out.stdout.is_empty() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(end_of(&job.steps()[0]), (Left::Code(3), Outcome::Failed));
}

/// A test that asks for a wait that is no time is told so, once, and gets the usual one.
#[test]
fn a_wait_for_the_record_that_is_no_time_is_said() {
    let job = Job::new();
    let mut step = job.step(true, &["--", "bash", "-c", "exit 3"]);
    let out = step.env("DEVKIT_RUN_DISK_WAIT", "soon").output().unwrap();
    let said = text(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "{said}");
    assert_eq!(said.matches("the usual wait for a step's record applies").count(), 1, "{said}");
}

/// A crash is a 32-bit code there; a launcher that kept the low byte would make some of them a success.
#[cfg(windows)]
#[test]
fn a_windows_crash_code_is_kept_whole() {
    let job = Job::new();
    let access_violation = 0xC000_0005_u32 as i32;
    let script = format!("exit {access_violation}");
    for recorded in [false, true] {
        let out = job.step(recorded, &["--", "cmd", "/c", &script]).output().unwrap();
        assert_eq!(out.status.code(), Some(access_violation), "recorded {recorded}");
    }
}

#[test]
fn a_step_names_the_tests_that_could_not_look_and_is_not_measured_when_all_must() {
    let job = Job::new();
    std::fs::create_dir(job.dir.path().join("temp")).unwrap();
    let blind = r#"printf '{"test":"t::a","package":"parts","reason":"no gauge","next":"install one"}\n' >> "$PADDOCK_NOT_MEASURED_FILE""#;
    let gone = r#"rm "$PADDOCK_NOT_MEASURED_FILE""#;
    let failed = format!("{blind}; exit 100");
    for (script, must, want, said) in [
        ("exit 0", true, 0, ""),
        (blind, true, 6, "::error::not measured: 1 tests (parts t::a)"),
        (gone, true, 6, "it is gone"),
        (
            failed.as_str(),
            true,
            100,
            "could not look: parts t::a: no gauge. Next: install one",
        ),
        (blind, false, 0, "::warning::not measured: 1 tests (parts t::a)"),
    ] {
        for recorded in [true, false] {
            // Without a record and without the need for an answer the command stands in the step's place, and nobody reads the file.
            if !recorded && !must {
                continue;
            }
            let mut args = vec!["--kind", "test"];
            args.extend(must.then_some("--must-look"));
            args.extend(["--", "bash", "-c", script]);
            let mut step = job.step(recorded, &args);
            let out = step.env_remove("PADDOCK_NOT_MEASURED_FILE").output().unwrap();
            let err = text(&out.stderr);
            assert_eq!(out.status.code(), Some(want), "{script} recorded {recorded}: {err}");
            assert!(
                err.contains(said) && (!said.is_empty() || !err.contains("not measured")),
                "{script} recorded {recorded}: {err}"
            );
        }
    }
}

/// `ci run` runs the coverage of `crates` in several lines (roadmap 1849). Whatever its caller says the phase is for, its tests that could not
/// look are named, once at its end, and its exit code stays its own.
#[test]
fn a_phase_names_the_tests_that_could_not_look_and_keeps_its_code() {
    let job = Job::new();
    std::fs::create_dir(job.dir.path().join("temp")).unwrap();
    std::fs::create_dir(job.repo().join("crates")).unwrap();
    // A real test that nobody asks passes too.
    let blind = |test: &str| {
        format!(
            r#"printf '{{"test":"{test}","package":"parts","reason":"no gauge","next":"install one"}}\n' >> "${{PADDOCK_NOT_MEASURED_FILE:-/dev/null}}""#
        )
    };
    let (a, b) = (blind("t::a"), blind("t::b"));
    let both = [
        "could not look: parts t::a: no gauge. Next: install one",
        "could not look: parts t::b: no gauge. Next: install one",
        "::warning::not measured: 2 tests (parts t::a, parts t::b); such a test counts as passed here",
    ];
    let gone = "::warning::not measured: which tests could not look is not known";
    for (lines, want, said) in [
        (vec!["true", "true"], 0, &[][..]),
        (vec![&a, "true", &b], 0, &both[..]),
        (vec![&a, &b, "exit 100", "true"], 100, &both[..]),
        (vec![&a, r#"rm "$PADDOCK_NOT_MEASURED_FILE""#], 0, &[gone, "it is gone"][..]),
        (
            vec![r#"rm "$PADDOCK_NOT_MEASURED_FILE"; mkdir "$PADDOCK_NOT_MEASURED_FILE""#],
            0,
            &[gone][..],
        ),
        (vec![r#"echo torn >> "$PADDOCK_NOT_MEASURED_FILE""#], 0, &["1 line(s)"][..]),
    ] {
        let contract = serde_json::json!({ "coverage": lines }).to_string();
        std::fs::write(job.repo().join("crates/paddock.ci.json"), contract).unwrap();
        for (recorded, kind) in [(true, &["--kind", "test"][..]), (false, &["--kind", "test"]), (true, &[])] {
            let mut run = job.ci(recorded);
            run.args(["run", "crates", "coverage"]).args(kind);
            let out = run.env_remove("PADDOCK_NOT_MEASURED_FILE").output().unwrap();
            let err = text(&out.stderr);
            assert_eq!(
                out.status.code(),
                Some(want),
                "{lines:?} recorded {recorded}: {}{err}",
                text(&out.stdout)
            );
            for line in said {
                assert_eq!(err.matches(line).count(), 1, "{lines:?} recorded {recorded} {kind:?}: {err}");
            }
            assert_eq!(err.contains("not measured"), !said.is_empty(), "{lines:?}: {err}");
        }
    }
    // Outside a job there is no folder for the file: a phase of tests says so, another has none to ask.
    std::fs::write(job.repo().join("crates/paddock.ci.json"), r#"{"coverage":["true"]}"#).unwrap();
    for (kind, said) in [("test", 1), ("check", 0)] {
        let mut run = job.ci(false);
        run.args(["run", "crates", "coverage", "--kind", kind]).env_remove("RUNNER_TEMP");
        let out = run.env_remove("PADDOCK_NOT_MEASURED_FILE").output().unwrap();
        let err = text(&out.stderr);
        assert_eq!((out.status.code(), err.matches(gone).count()), (Some(0), said), "{kind}: {err}");
    }
}

/// `run-test` names the file itself, and a later step of its job reads it.
#[test]
fn a_file_that_the_job_names_is_left_to_the_job() {
    let job = Job::new();
    let file = job.dir.path().join("named");
    let script = r#"printf '{"test":"a","reason":"no gauge"}\n' >> "$PADDOCK_NOT_MEASURED_FILE""#;
    for (must, want) in [(false, 0), (true, 6)] {
        let mut args = vec!["--kind", "test"];
        args.extend(must.then_some("--must-look"));
        args.extend(["--", "bash", "-c", script]);
        let mut step = job.step(true, &args);
        let out = step.env("PADDOCK_NOT_MEASURED_FILE", &file).output().unwrap();
        assert_eq!(out.status.code(), Some(want), "{}", text(&out.stderr));
        assert_eq!(text(&out.stderr).contains("not measured"), must, "{}", text(&out.stderr));
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap().lines().count(), 2);
}

/// Only Linux' root needs `setpriv`. The one found here says that it was asked and runs nothing; the job of paddock-dev on Linux is root's.
#[cfg(unix)]
#[test]
fn only_a_root_that_must_obey_file_rights_starts_its_command_through_setpriv() {
    let job = Job::new();
    let bin = job.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let asked = paddock_testkit::Actions::new().stdout_with("asked: {args}");
    paddock_testkit::StandIn::new(&bin, "setpriv").answers(asked).install().unwrap();
    std::fs::create_dir(job.repo().join("crates")).unwrap();
    std::fs::write(job.repo().join("crates/paddock.ci.json"), r#"{"coverage":["echo ran"]}"#).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let root = cfg!(target_os = "linux") && paddock_proc::effective_uid() == 0;
    let step = (["step"], ["--", "bash", "-c", "echo ran"].as_slice());
    let phase = (["run"], ["crates", "coverage"].as_slice());
    for (name, rest) in [step, phase] {
        for obey in [true, false] {
            let mut c = job.ci(true);
            c.args(name).args(obey.then_some("--obey-file-rights")).args(rest);
            let out = c.env("PATH", &path).output().unwrap();
            let said = text(&out.stdout);
            assert!(out.status.success(), "{said}{}", text(&out.stderr));
            let asked =
                said.contains("asked: --bounding-set=-dac_override,-dac_read_search --inh-caps=-dac_override,-dac_read_search -- bash ");
            assert_eq!(asked, root && obey, "{name:?} {obey}: {said}");
            assert_eq!(said.lines().any(|l| l == "ran"), !asked, "{name:?} {obey}: {said}");
        }
    }
}

/// The key of its record is missing then; the step itself is not touched.
#[test]
fn a_step_in_a_repository_git_cannot_read_says_so_and_ends_as_its_command_did() {
    let job = Job::with_broken_git();
    let out = job.step(true, &["--", "bash", "-c", "echo made; exit 3"]).output().unwrap();
    assert_eq!((out.status.code(), text(&out.stdout).as_str()), (Some(3), "made\n"));
    assert!(
        text(&out.stderr).contains("the tree this step ran on is not known"),
        "{}",
        text(&out.stderr)
    );
    // Outside a repository there is nothing to record, and no git to complain about.
    std::fs::remove_dir(job.repo().join(".git")).unwrap();
    let out = job.step(true, &["--", "bash", "-c", "exit 3"]).output().unwrap();
    assert_eq!(out.status.code(), Some(3));
    assert!(!text(&out.stderr).contains("not known"), "{}", text(&out.stderr));
}

#[test]
fn arguments_and_output_pass_unchanged() {
    let job = Job::new();
    let odd = ["a  b", "q\"uo'te", "", "*", "$HOME", "--name", "-- x", "\u{e4}"];
    let script = "printf '[%s]' \"$@\"; printf 'one\\n'; printf 'two\\n' >&2; printf '\\377\\n'; printf 'three' >&2; exit 4";
    let mut args = vec!["--name", "odd", "--", "bash", "-c", script, "x"];
    args.extend(odd);
    let run = |recorded| job.step(recorded, &args).output().unwrap();
    let (plain, recorded): (Output, Output) = (run(false), run(true));
    // Git's bash on Windows splits quotes and stars its own way, whoever starts it: what it prints without the tool is what counts.
    let mut bare = TestCommand::new("bash");
    let bare = bare.args(["-c", script, "x"]).args(odd).current_dir(job.repo()).output().unwrap();
    assert_eq!((&plain.stdout, &plain.stderr), (&bare.stdout, &bare.stderr));
    let want: String = odd.iter().map(|a| format!("[{a}]")).collect();
    assert!(cfg!(windows) || text(&plain.stdout).starts_with(&want), "{}", text(&plain.stdout));
    assert_eq!((&plain.stdout, &plain.stderr), (&recorded.stdout, &recorded.stderr));
    assert_eq!((plain.status.code(), recorded.status.code()), (Some(4), Some(4)));
    let steps = job.steps();
    let Event::StepEnd(end) = &steps[0].last().unwrap().event else {
        panic!()
    };
    assert_eq!(end.used.output_bytes, Ok((plain.stdout.len() + plain.stderr.len()) as u64));
}

/// The command has ended, its last output is still on the way, and who reads it is slow: every byte arrives.
#[test]
fn the_last_output_waits_for_a_slow_reader() {
    use std::io::Read;
    const ALL: usize = 200 * 1024;
    // More than the pipe to the reader holds, less than what fits on the whole way: the command can end.
    const LATE: usize = 70 * 1024;
    let job = Job::new();
    let script = format!("head -c {ALL} /dev/zero");
    let mut child = job
        .step(true, &["--", "bash", "-c", &script])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = child.stdout.take().unwrap();
    let mut got = vec![0; ALL - LATE];
    out.read_exact(&mut got).unwrap();
    let launcher = paddock_proc::ProcessId::of(child.id()).unwrap();
    // Longer than it waits for output of which nothing comes.
    let busy = std::time::Duration::from_secs(2);
    let left = paddock_testkit::wait::poll_until_within(busy, || launcher.has_ended());
    assert!(!left, "the launcher left while its reader still had output to get");
    out.read_to_end(&mut got).unwrap();
    assert_eq!((got.len(), child.wait().unwrap().code()), (ALL, Some(0)));
}

/// What `ci step -- bash -c <script> <to> | head -1` prints, and the step's exit code below it.
fn read_one_line(job: &Job, recorded: bool, script: &str, to: &str) -> String {
    let mut c = TestCommand::new("bash");
    c.current_dir(job.repo()).env("DEV", crate::dev_bin::PATH).env("SCRIPT", script);
    c.env("GITHUB_JOB", "Quick checks").env("GITHUB_RUN_ID", "77");
    c.env("RUNNER_TEMP", job.dir.path().join("temp"));
    c.env("DEVKIT_RECORD", if recorded { "1" } else { "" });
    let line = format!("\"$DEV\" ci step -- bash -c \"$SCRIPT\" {to} | head -1; echo \"${{PIPESTATUS[0]}}\"");
    text(&c.args(["-c", &line]).output().unwrap().stdout)
}

/// The command ends by the closed pipe, as without the launcher. On Windows a program of Git's bash that ends by SIGPIPE has the exit
/// code 0x0d00, of which the shell shows the low byte, 0.
#[test]
fn a_closed_output_ends_the_command_as_without_the_launcher() {
    let job = Job::new();
    for (script, to) in [("exec yes", ""), ("exec yes >&2", "2>&1 >/dev/null")] {
        let (plain, recorded) = (read_one_line(&job, false, script, to), read_one_line(&job, true, script, to));
        assert!(plain.starts_with("y\n") && (cfg!(windows) || !plain.ends_with("\n0\n")), "{plain}");
        assert_eq!(plain, recorded, "{script}");
    }
}

#[test]
fn a_command_that_is_not_there_is_127() {
    let job = Job::new();
    for recorded in [false, true] {
        let out = job.step(recorded, &["--", "no-such-program-here"]).output().unwrap();
        assert_eq!(out.status.code(), Some(127));
        let said = text(&out.stderr);
        assert!(said.contains("`no-such-program-here`") && said.lines().count() == 1, "{said}");
    }
}

#[test]
fn a_record_says_the_job_the_step_its_kind_and_one_key_for_one_input() {
    let job = Job::new();
    let git = |args: &[&str]| {
        let mut c = TestCommand::new("git");
        c.args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ]);
        assert!(c.args(args).current_dir(job.repo()).output().unwrap().status.success(), "{args:?}");
    };
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "one"]);
    let args = |script| ["--name", "Build it", "--kind", "compile", "--", "bash", "-c", script];
    for script in ["true", "true", "exit 0"] {
        assert!(job.step(true, &args(script)).output().unwrap().status.success());
    }
    let mut keys = Vec::new();
    for step in job.steps() {
        let first = &step[0];
        assert!(
            matches!(&first.event, Event::StepStart(s, Work::Compile, about) if s.program.as_str() == "bash"
            && about.purpose.as_ref().is_some_and(|p| p.as_str() == "trial"))
        );
        assert_eq!(
            (first.place.step.as_str(), first.place.job.as_ref().unwrap().as_str()),
            ("Build it", "Quick checks")
        );
        keys.extend(step.iter().filter_map(|l| match &l.event {
            Event::Fact(Fact::Reuse(r)) => {
                assert!(r.kind.as_str() == "tree" && matches!(r.answer, ReuseAnswer::Miss(_)));
                Some(r.key.as_str().to_string())
            }
            Event::Fact(other) => panic!("{other:?}"),
            _ => None,
        }));
    }
    keys.sort();
    assert_eq!(keys.len(), 3);
    keys.dedup();
    assert_eq!(keys.len(), 2, "the same step twice, and another command: {keys:?}");
}

/// Whatever keeps the record from being written costs one line and never the step.
/// Only throttle on a developer's machine writes down a command line and what else runs (decision 1677 of 2026-12-23).
#[test]
fn a_jobs_record_holds_no_argument_and_no_local_file() {
    let job = Job::new();
    let out = job.step(true, &["--", "bash", "-c", "exit 0", "telling-word"]).output().unwrap();
    assert!(!(text(&out.stdout) + &text(&out.stderr)).contains("telling-word"), "{out:?}");
    let mut files = 0;
    for run in std::fs::read_dir(job.records()).unwrap() {
        for file in std::fs::read_dir(run.unwrap().path()).unwrap() {
            let path = file.unwrap().path();
            files += 1;
            assert!(
                !path.file_name().unwrap().to_string_lossy().starts_with("local-"),
                "{}",
                path.display()
            );
            assert!(
                !std::fs::read_to_string(&path).unwrap().contains("telling-word"),
                "{}",
                path.display()
            );
        }
    }
    assert!(files > 0, "there is a record");
}

#[test]
fn a_step_that_cannot_be_recorded_runs_all_the_same() {
    let run = |job: &Job, change: &dyn Fn(&mut TestCommand)| {
        let mut c = job.step(true, &["--", "bash", "-c", "printf out; exit 3"]);
        change(&mut c);
        let out = c.output().unwrap();
        assert_eq!((out.status.code(), text(&out.stdout)), (Some(3), "out".into()));
        // No step has a record: at most a note beside the others says so.
        let beside = std::fs::read_dir(job.records().join("ci-77-1-quick-checks"))
            .into_iter()
            .flatten()
            .flatten();
        let names: Vec<String> = beside.map(|f| f.file_name().to_string_lossy().into_owned()).collect();
        assert!(names.iter().all(|n| n.starts_with(read::UNRECORDED)), "{names:?}");
        text(&out.stderr)
    };
    let one_line = |said: String, why: &str| {
        assert!(
            said.lines().count() == 1 && said.contains("not recorded") && said.contains(why),
            "{said}"
        );
    };
    one_line(run(&Job::new(), &|c| _ = c.env_remove("GITHUB_RUN_ID")), "GITHUB_RUN_ID");
    one_line(run(&Job::new(), &|c| _ = c.env_remove("RUNNER_TEMP")), "RUNNER_TEMP");
    let job = Job::new();
    std::fs::write(job.repo().join("docs/runs.toml"), "[record]\n").unwrap();
    one_line(run(&job, &|_| {}), "docs/runs.toml");
    let job = Job::new();
    std::fs::create_dir_all(job.dir.path().join("temp")).unwrap();
    std::fs::write(job.records(), "a file where the folder should be").unwrap();
    let said = run(&job, &|_| {});
    assert!(said.contains("; nothing beside the records says so either: "), "{said}");
    one_line(said, ".clef");
    // Switched off in the settings: nothing to say.
    let job = Job::new();
    std::fs::write(
        job.repo().join("docs/runs.toml"),
        SETTINGS.replace("enabled = true", "enabled = false"),
    )
    .unwrap();
    assert_eq!(run(&job, &|_| {}), "");
}

/// Each step of a job that compiles or tests waits for room and says so in its record; a landing's never do.
#[test]
fn each_heavy_step_of_a_job_waits_for_room() {
    let job = Job::new();
    // By this limit every machine is full, so nothing depends on this one.
    let waited = |name: &str, kind: &str, id: &str| {
        let mut c = job.step(true, &["--name", name, "--kind", kind, "--", "git", "--version"]);
        c.env("DEVKIT_RUN_WAIT_IDLE", "101").env("DEVKIT_RUN_WAIT_MAX", "1");
        c.env("GITHUB_REF", "refs/heads/ci/x").env("PADDOCK_DISPATCH_ID", id);
        c.env("DEVKIT_RUN_DIR", job.dir.path().join("shared"));
        c.env_remove("DEVKIT_RUN_ROOM");
        let out = c.output().unwrap();
        assert!(out.status.success());
        let said = text(&out.stderr);
        assert_eq!(said.contains("threads unchanged"), said.contains("no room after"), "{said}");
        said.contains("no room after")
    };
    std::fs::create_dir_all(job.dir.path().join("temp")).unwrap();
    assert!(!waited("A", "test", "0123456789abcdef.full.landing"), "a landing holds its runner");
    assert!(!waited("B", "setup", ""), "it neither compiles nor tests");
    assert!(waited("C", "compile", ""), "the first one");
    assert!(waited("D", "test", ""), "the next one too");
    let waits = job.steps().concat().into_iter().filter_map(|l| match l.event {
        Event::Fact(Fact::Service(s)) => Some(s.service.as_str().to_string()),
        _ => None,
    });
    // `git` takes no number of threads, and the record says that the late step got none.
    assert_eq!(
        waits.collect::<Vec<_>>(),
        ["room-processor", "room-threads", "room-processor", "room-threads"]
    );
    // The longest wait ends in a start with one thread, where the command takes a number; and what it starts does not wait again.
    #[cfg(unix)]
    {
        let tool = job.dir.path().join("vitest");
        paddock_testkit::exe::write_program(&tool, "#!/bin/sh\necho \"$DEVKIT_RUN_ROOM $*\"\n").unwrap();
        // A `run` below a landing's step, or below one that has waited, does not look for room itself: the wait is settled.
        let below = |id: &str| {
            let mut c = job.step(true, &["--name", "L", "--kind", "test", "--", tool.to_str().unwrap(), "run"]);
            c.env("DEVKIT_RUN_WAIT_IDLE", "101").env("DEVKIT_RUN_WAIT_MAX", "1");
            c.env("GITHUB_REF", "refs/heads/ci/x").env("PADDOCK_DISPATCH_ID", id);
            c.env("DEVKIT_RUN_DIR", job.dir.path().join("shared"));
            c.env_remove("DEVKIT_RUN_ROOM");
            text(&c.output().unwrap().stdout)
        };
        assert_eq!(below("0123456789abcdef.full.landing"), "1 run\n", "a landing");
        assert_eq!(below(""), "1 --maxWorkers=1 run\n", "one that waited");
        let mut c = job.step(true, &["--name", "H", "--kind", "test", "--", tool.to_str().unwrap(), "run"]);
        c.env("DEVKIT_RUN_WAIT_IDLE", "101").env("DEVKIT_RUN_WAIT_MAX", "1");
        c.env("DEVKIT_RUN_DIR", job.dir.path().join("shared"));
        c.env_remove("DEVKIT_RUN_ROOM");
        assert_eq!(text(&c.output().unwrap().stdout), "1 --maxWorkers=1 run\n");
        // The whole-workspace Clippy steps are of the kind `check`, and are the largest compile.
        let cargo = job.dir.path().join("cargo");
        std::fs::copy(&tool, &cargo).unwrap();
        let mut c = job.step(true, &["--name", "K", "--kind", "check", "--", cargo.to_str().unwrap(), "clippy"]);
        c.env("DEVKIT_RUN_WAIT_IDLE", "101").env("DEVKIT_RUN_WAIT_MAX", "1");
        c.env("DEVKIT_RUN_DIR", job.dir.path().join("shared"));
        c.env_remove("DEVKIT_RUN_ROOM");
        assert_eq!(text(&c.output().unwrap().stdout), "1 clippy --jobs=1\n");
        // The lines of `ci run` are not changed, and a late start says so.
        std::fs::create_dir_all(job.repo().join("crates")).unwrap();
        let line = serde_json::json!({ "checks": [format!("{} run", tool.display())] });
        std::fs::write(job.repo().join("crates/paddock.ci.json"), line.to_string()).unwrap();
        let mut c = job.ci(true);
        c.args(["run", "crates", "checks", "--kind", "test", "--root"]).arg(job.repo());
        c.env("DEVKIT_RUN_WAIT_IDLE", "101").env("DEVKIT_RUN_WAIT_MAX", "1");
        c.env("DEVKIT_RUN_DIR", job.dir.path().join("shared"));
        c.env_remove("DEVKIT_RUN_ROOM");
        let out = c.output().unwrap();
        let said = format!("{}{}", text(&out.stdout), text(&out.stderr));
        assert!(said.contains("threads unchanged"), "{said}");
    }
}

/// Writes a script into the checkout of `job` and answers with the command that runs it there.
fn script(job: &Job, name: &str, text: &str) -> String {
    std::fs::write(job.repo().join(name), text).unwrap();
    format!("bash {name}")
}

/// Each of the two waits for the other's file: one after the other, the first would never end (roadmap 1924).
#[test]
fn a_second_command_runs_at_the_same_time_and_prints_after_the_first() {
    for recorded in [false, true] {
        let job = Job::new();
        let wait = |mine: &str, other: &str| {
            format!("echo {mine} begins; echo {mine} > {mine}; until [ -e {other} ]; do sleep 0.05; done; echo {mine} ends")
        };
        script(&job, "first.sh", &wait("one", "two"));
        let beside = format!("Second={}", script(&job, "second.sh", &wait("two", "one")));
        let args = ["--name", "First", "--kind", "check", "--beside", &beside, "--", "bash", "first.sh"];
        let out = job.step(recorded, &args).output().unwrap();
        let said = text(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "{said}");
        assert_eq!(text(&out.stdout), "one begins\none ends\ntwo begins\ntwo ends\n");
        assert!(said.contains("First ended well") && said.contains("Second ended well"), "{said}");
        if recorded {
            let steps = job.steps();
            let mut names: Vec<&str> = steps.iter().map(|s| s[0].place.step.as_str()).collect();
            names.sort_unstable();
            assert_eq!(names, ["First", "Second"]);
        }
    }
}

#[test]
fn either_of_two_commands_makes_the_step_red_and_is_named() {
    let job = Job::new();
    for (first, second, code, named) in [
        (0, 0, 0, &[][..]),
        (0, 5, 5, &["Second failed (exit 5)"]),
        (3, 0, 3, &["First failed (exit 3)"]),
        (3, 5, 3, &["First failed (exit 3)", "Second failed (exit 5)"]),
    ] {
        script(&job, "first.sh", &format!("exit {first}"));
        let beside = format!("Second={}", script(&job, "second.sh", &format!("exit {second}")));
        let args = ["--name", "First", "--beside", &beside, "--", "bash", "first.sh"];
        let out = job.step(true, &args).output().unwrap();
        let said = text(&out.stderr);
        assert_eq!(out.status.code(), Some(code), "{said}");
        assert_eq!(said.matches("::error::").count(), named.len(), "{said}");
        assert!(named.iter().all(|n| said.contains(n)), "{said}");
    }
    let gone = ["--beside", "Second=no-such-program-here", "--", "bash", "-c", "exit 0"];
    assert_eq!(job.step(true, &gone).output().unwrap().status.code(), Some(127));
}

/// Each of two commands that run side by side asks for room itself, and each record says so: both are heavy.
#[test]
fn each_of_two_commands_waits_for_room_by_itself() {
    let job = Job::new();
    std::fs::create_dir_all(job.dir.path().join("temp")).unwrap();
    let args = [
        "--name",
        "First",
        "--kind",
        "compile",
        "--beside",
        "Second=git --version",
        "--",
        "git",
        "--version",
    ];
    let mut c = job.step(true, &args);
    // By this limit every machine is full, so nothing depends on this one.
    c.env("DEVKIT_RUN_WAIT_IDLE", "101").env("DEVKIT_RUN_WAIT_MAX", "1");
    c.env("GITHUB_REF", "refs/heads/ci/x")
        .env("DEVKIT_RUN_DIR", job.dir.path().join("shared"));
    c.env_remove("DEVKIT_RUN_ROOM");
    let out = c.output().unwrap();
    let said = text(&out.stderr);
    assert!(out.status.success(), "{said}");
    assert_eq!(said.matches("no room after").count(), 2, "{said}");
    let steps = job.steps();
    assert_eq!(steps.len(), 2);
    for step in steps {
        let name = step[0].place.step.as_str().to_string();
        let waited = step
            .iter()
            .any(|l| matches!(&l.event, Event::Fact(Fact::Service(s)) if s.service.as_str().starts_with("room-")));
        assert!(waited, "{name}");
    }
}

#[test]
fn a_step_inside_a_step_has_a_record_of_its_own_below_the_first() {
    let job = Job::new();
    let dev = crate::dev_bin::PATH;
    let args = [
        "--name", "outer", "--", dev, "ci", "step", "--name", "inner", "--", "bash", "-c", "exit 0",
    ];
    let out = job.step(true, &args).output().unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    let steps = job.steps();
    assert_eq!(steps.len(), 2);
    let of = |name: &str| steps.iter().find(|s| s[0].place.step.as_str() == name).unwrap();
    let (outer, inner) = (&of("outer")[0].place, &of("inner")[0].place);
    assert_eq!((&outer.parent, &inner.parent), (&None, &Some(outer.span.clone())));
    assert_eq!(outer.trace, inner.trace);
}

/// The lines of `ci run` keep their exit codes and their log, and each has a record of its own.
#[test]
fn the_lines_of_a_phase_are_recorded_one_by_one() {
    let job = Job::new();
    std::fs::create_dir_all(job.repo().join("tools")).unwrap();
    let contract = r#"{"checks": ["printf one", "exit 7"], "slow": ["sleep 600"]}"#;
    std::fs::write(job.repo().join("tools").join("paddock.ci.json"), contract).unwrap();
    let run = |recorded, args: &[&str]| job.ci(recorded).args(["run", "tools"]).args(args).output().unwrap();
    // The times in the log differ from run to run.
    let log = |out: &Output| {
        text(&out.stdout)
            .lines()
            .filter(|l| !l.contains(" s)") && !l.starts_with("ci run"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let (plain, recorded) = (run(false, &["checks"]), run(true, &["checks", "--kind", "check"]));
    assert_eq!(
        (plain.status.code(), recorded.status.code()),
        (Some(7), Some(7)),
        "{}",
        text(&recorded.stderr)
    );
    assert_eq!(log(&plain), log(&recorded));
    let out = run(true, &["slow", "--max-secs", "1"]);
    assert_eq!(out.status.code(), Some(124), "{}", text(&out.stdout));
    let mut found: Vec<_> = job
        .steps()
        .iter()
        .map(|s| (s[0].place.step.as_str().to_string(), end_of(s).1))
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    let want = [
        ("tools checks 1/2", Outcome::Ok),
        ("tools checks 2/2", Outcome::Failed),
        ("tools slow", Outcome::Cancelled),
    ];
    assert_eq!(found, want.map(|(n, o)| (n.to_string(), o)));
}

#[cfg(unix)]
mod processes {
    use super::*;
    use paddock_proc::ProcessId;
    use std::io::Write;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::ExitStatusExt;
    use std::path::Path;
    use std::process::Stdio;

    #[test]
    fn a_command_that_dies_by_a_signal_looks_the_same_to_a_shell() {
        let job = Job::new();
        for recorded in [false, true] {
            let out = job.step(recorded, &["--", "bash", "-c", "kill -9 $$"]).output().unwrap();
            assert_eq!(shell_code(out.status), 137, "recorded {recorded}");
        }
        assert_eq!(end_of(&job.steps()[0]), (Left::Signal(9), Outcome::Failed));
    }

    /// The process that wrote its id into `file`.
    fn told(file: &Path) -> ProcessId {
        paddock_testkit_start::recorded::read_pid_file(file, "the script").expect_running("the script's process")
    }

    /// A launcher inside another sees the same programs: each is counted once, where it ran.
    #[test]
    fn a_step_inside_a_step_counts_its_programs_once() {
        let job = Job::new();
        // Ends once both launchers have written the helper down.
        let script = format!(
            "sleep 600 & p=$!; n=0; until [ $((n+=1)) -gt 3000 ] || [ \"$(grep -l \"\\\"program.start\\\".*\\\"Pid\\\":$p[,}}]\" '{}'/*/programs-*.clef | wc -l)\" -eq 2 ]; do sleep 0.1; done; kill $p; echo $p",
            job.records().display()
        );
        let dev = crate::dev_bin::PATH;
        let inner = [
            "--name", "outer", "--", dev, "ci", "step", "--name", "inner", "--", "bash", "-c", &script,
        ];
        let out = job.step(true, &inner).output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
        let pid: u32 = text(&out.stdout).trim().parse().unwrap();
        let run = job.run();
        let place = |name: &str| {
            run.parts()
                .0
                .iter()
                .filter_map(|s| s.place())
                .find(|p| p.step.as_str() == name)
                .unwrap()
        };
        assert_eq!(place("inner").parent.as_ref(), Some(&place("outer").span));
        assert_eq!(place("outer").parent, None);
        let programs = run.programs();
        let found: Vec<_> = programs
            .iter()
            .filter(|p| p.start.process.pid() == pid)
            .map(|p| p.step.step.as_str())
            .collect();
        assert_eq!(found, ["inner"]);
    }

    /// A compiler cache's server holds the step's output open; the step ends when its command does.
    #[test]
    fn a_helper_that_holds_the_output_does_not_hold_the_step() {
        let job = Job::new();
        let file = job.dir.path().join("pid");
        let script = format!("sleep 600 & echo $! > '{}'; printf done", file.display());
        let out = job.step(true, &["--", "bash", "-c", &script]).output().unwrap();
        let helper = told(&file);
        let runs = helper.confirmed_running();
        paddock_proc::kill_tree(helper);
        assert!(runs, "the step waited for its helper, or ended it");
        assert_eq!((out.status.code(), text(&out.stdout)), (Some(0), "done".into()));
        assert!(
            text(&out.stderr).contains("goes on, but can no longer print"),
            "{}",
            text(&out.stderr)
        );
    }

    /// What the launcher has to say about a helper has no reader either.
    #[test]
    fn a_closed_output_with_a_helper_left_behind_changes_nothing() {
        let job = Job::new();
        let file = job.dir.path().join("pid");
        let script = format!("sleep 600 >/dev/null 2>&1 & echo $! > '{}'; exec yes", file.display());
        let plain = read_one_line(&job, false, &script, "2>&1");
        // Without the launcher nobody else ends it.
        paddock_proc::kill_tree(told(&file));
        assert!(plain.starts_with("y\n") && (cfg!(windows) || !plain.ends_with("\n0\n")), "{plain}");
        assert_eq!(plain, read_one_line(&job, true, &script, "2>&1"));
    }

    #[test]
    fn a_stop_reaches_the_command_and_the_launcher_ends_by_it() {
        let job = Job::new();
        let (file, saw) = (job.dir.path().join("pid"), job.dir.path().join("saw"));
        let script = format!(
            "trap 'echo yes > \"{}\"; exit 5' TERM; echo $$ > '{}'; n=0; while [ $n -lt 3000 ]; do n=$((n+1)); sleep 0.1; done",
            saw.display(),
            file.display()
        );
        let mut child = job
            .step(true, &["--", "bash", "-c", &script])
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let command = told(&file);
        let launcher = ProcessId::of(child.id()).unwrap();
        assert_ne!(command, launcher);
        assert!(paddock_proc::ask(launcher));
        let status = child.wait().unwrap();
        assert_eq!(status.signal(), Some(15), "{status:?}");
        assert!(saw.try_exists().unwrap(), "the command was not told");
        assert!(!command.confirmed_running());
        assert_eq!(end_of(&job.steps()[0]), (Left::Code(5), Outcome::Cancelled));
    }

    /// A stop ends both commands of a step, and nothing that they started stays.
    #[test]
    fn a_stop_ends_both_commands() {
        for recorded in [false, true] {
            let job = Job::new();
            let lasting = |name: &str| {
                let pid = job.dir.path().join(name);
                let text = format!("sleep 600 & echo $! > '{0}.helper'; echo $$ > '{0}'; wait", pid.display());
                (script(&job, &format!("{name}.sh"), &text), pid)
            };
            let ((_, first), (second, second_pid)) = (lasting("first"), lasting("second"));
            let beside = format!("Second={second}");
            let args = ["--name", "First", "--beside", &beside, "--", "bash", "first.sh"];
            let mut child = job
                .step(recorded, &args)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let all: Vec<ProcessId> = [&first, &second_pid]
                .into_iter()
                .flat_map(|pid| [told(pid), told(&pid.with_extension("helper"))])
                .collect();
            assert!(paddock_proc::ask(ProcessId::of(child.id()).unwrap()));
            assert_eq!(child.wait().unwrap().signal(), Some(15), "recorded {recorded}");
            for process in all {
                assert!(!process.confirmed_running(), "recorded {recorded}: {process:?}");
            }
        }
    }

    /// A stop while a step still waits for room: its command never starts, and neither does a second one beside it.
    fn stop_during_the_wait(two: bool) {
        let job = Job::new();
        std::fs::create_dir_all(job.dir.path().join("temp")).unwrap();
        let started = |name: &str| job.dir.path().join(name);
        let starts = |name: &str| script(&job, &format!("{name}.sh"), &format!("echo yes > '{}'", started(name).display()));
        starts("first");
        let beside = format!("Second={}", starts("second"));
        let mut args = vec!["--name", "First", "--kind", "test"];
        if two {
            args.extend(["--beside", beside.as_str()]);
        }
        args.extend(["--", "bash", "first.sh"]);
        let mut c = job.step(true, &args);
        // By this limit every machine is full, and the longest wait is far longer than this test.
        c.env("DEVKIT_RUN_WAIT_IDLE", "101").env("DEVKIT_RUN_WAIT_MAX", "3600");
        c.env("GITHUB_REF", "refs/heads/ci/x")
            .env("DEVKIT_RUN_DIR", job.dir.path().join("shared"));
        c.env_remove("DEVKIT_RUN_ROOM");
        let mut child = c.stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
        // Kept until the end: the step still writes there when it is stopped.
        let mut lines = std::io::BufRead::lines(std::io::BufReader::new(child.stderr.take().unwrap()));
        let all = 1 + usize::from(two);
        let waits = lines.by_ref().map(Result::unwrap).filter(|l| l.contains("waits for room"));
        assert_eq!(waits.take(all).count(), all, "each says that it waits");
        assert!(paddock_proc::ask(ProcessId::of(child.id()).unwrap()));
        assert_eq!(child.wait().unwrap().signal(), Some(15), "two: {two}");
        for name in ["first", "second"] {
            assert!(!started(name).try_exists().unwrap(), "two: {two}: {name} started");
        }
    }

    #[test]
    fn a_stop_during_the_wait_of_one_command_starts_nothing() {
        stop_during_the_wait(false);
    }

    #[test]
    fn a_stop_during_the_wait_of_two_commands_starts_neither() {
        stop_during_the_wait(true);
    }

    /// So does one of a step without a record that waits for its command because of what the tests have to say.
    #[test]
    fn a_stop_reaches_the_command_of_a_step_without_a_record() {
        // Never asked to record, and asked but not able to: the listener is there already then.
        for broken in [false, true] {
            let job = Job::new();
            std::fs::create_dir_all(job.dir.path().join("temp")).unwrap();
            if broken {
                std::fs::write(job.records(), "a file where the folder should be").unwrap();
            }
            let (file, saw) = (job.dir.path().join("pid"), job.dir.path().join("saw"));
            // It would end by itself too, and then without this word.
            let script = format!(
                "trap 'echo yes > \"{}\"; exit 5' TERM; echo $$ > '{}'; n=0; while [ $n -lt 300 ]; do n=$((n+1)); sleep 0.1; done",
                saw.display(),
                file.display()
            );
            let mut child = job
                .step(broken, &["--kind", "test", "--must-look", "--", "bash", "-c", &script])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let command = told(&file);
            let launcher = ProcessId::of(child.id()).unwrap();
            assert_ne!(command, launcher);
            assert!(paddock_proc::ask(launcher));
            assert_eq!(child.wait().unwrap().signal(), Some(15), "broken = {broken}");
            assert!(saw.try_exists().unwrap(), "broken = {broken}: the command was not told");
            assert!(!command.confirmed_running(), "broken = {broken}");
        }
    }

    /// The end nobody reads, and an output into which not one more byte goes: a socket, which can be filled without waiting.
    fn full_output() -> (UnixStream, OwnedFd) {
        let (unread, mut full) = UnixStream::pair().unwrap();
        full.set_nonblocking(true).unwrap();
        // Single bytes at the end: a larger piece is refused while there is still room for a smaller one.
        for piece in [&[0u8; 4096][..], &[0]] {
            while full.write(piece).is_ok() {}
        }
        full.set_nonblocking(false).unwrap();
        (unread, full.into())
    }

    /// The command has ended, nobody reads its last output, and the job is stopped: the launcher ends by the stop, as the command would.
    #[test]
    fn a_stop_ends_a_launcher_whose_reader_does_not_read() {
        let job = Job::new();
        let file = job.dir.path().join("pid");
        let script = format!("echo $$ > '{}'; echo last", file.display());
        // Kept to the end and never read. Full from the start: how much a pipe holds is no test's to know. Linux cuts new ones to a page or
        // two when a user has many (`pipe-user-pages-soft`, pipe(7)), and a command that waits for room never ends (run 11815).
        let (_unread, full) = full_output();
        let mut child = job.step(true, &["--", "bash", "-c", &script]).stdout(full).spawn().unwrap();
        // It is over at once, often before its id is read.
        let command = paddock_testkit_start::recorded::read_pid_file(&file, "the script");
        paddock_testkit::wait::wait_until("the end of the step's command", || command.has_ended());
        let launcher = ProcessId::of(child.id()).unwrap();
        assert!(paddock_proc::ask(launcher));
        assert_eq!(child.wait().unwrap().signal(), Some(15));
        assert_eq!(end_of(&job.steps()[0]), (Left::Code(0), Outcome::Cancelled));
    }

    /// The tool as somebody who is not root: the guard of a step's programs does not serve root (ADR 0076), and the Linux jobs are root's.
    /// `job` is opened to that user, who gets a copy of the tool and folders of its own, because the checkout and the test's folders are root's.
    fn as_a_user(job: &Job) -> TestCommand {
        use std::os::unix::fs::{PermissionsExt, chown};
        if paddock_proc::effective_uid() != 0 {
            return crate::dev_bin::command();
        }
        const NOBODY: u32 = 65534;
        let dir = job.dir.path();
        std::fs::set_permissions(dir, PermissionsExt::from_mode(0o777)).unwrap();
        let tool = dir.join("paddock-dev");
        paddock_testkit::exe::write_program(&tool, std::fs::read(crate::dev_bin::PATH).unwrap()).unwrap();
        let mut c = TestCommand::new("setpriv");
        crate::dev_bin::harden(&mut c);
        c.args([&format!("--reuid={NOBODY}"), &format!("--regid={NOBODY}")]);
        c.args(["--clear-groups", "--no-new-privs", "--"]).arg(&tool);
        for (var, name) in [("HOME", "home"), ("TMPDIR", "tmp"), ("XDG_STATE_HOME", "state")] {
            let own = dir.join(name);
            std::fs::create_dir(&own).unwrap();
            chown(&own, Some(NOBODY), Some(NOBODY)).unwrap();
            c.env(var, own);
        }
        c
    }

    #[test]
    fn a_launcher_that_is_killed_leaves_nothing_running() {
        let job = Job::new();
        let file = job.dir.path().join("pid");
        let script = format!(
            "echo $$ > '{}'; n=0; while [ $n -lt 3000 ]; do n=$((n+1)); sleep 0.1; done",
            file.display()
        );
        let mut step = job.ci_of(as_a_user(&job), true);
        let mut child = step
            .args(["step", "--", "bash", "-c", &script])
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let command = told(&file);
        child.kill().unwrap();
        child.wait().unwrap();
        paddock_testkit::wait::wait_until("the end of the step's command", || !command.confirmed_running());
    }
}

/// `ci failed-first` with the real program and a `cargo` that answers from files: whether a record is kept or not, a test that fails again ends
/// the job, and one that is gone does not keep the others from running. Without a record a step used to become its command, and with it the
/// answer of the first command was the answer of all.
#[cfg(unix)]
#[test]
fn a_test_that_fails_again_ends_the_job_with_and_without_a_record() {
    let cargo = r#"#!/bin/sh
echo "$*" >> "$ASKED"
case "$*" in
  *--no-run*) exit 0 ;;
  *"nextest list"*) echo '{"test-count":1,"rust-suites":{"a::it":{"binary-id":"a::it","status":"listed","testcases":{"x":{"ignored":false,"filter-match":{"status":"matches"}}}}}}' ;;
  *) echo "running x"; case "$REPORT" in *none*) ;; *) echo "$REPORT" > target/nextest/ci/junit.xml ;; esac; exit "$ENDS" ;;
esac
"#;
    for recorded in [true, false] {
        // The second one passed at its second try: red, but the job goes on (roadmap 1994, review 960).
        // The third left no report of its own.
        for (ends, code, how, stops) in [
            ("100", 5, "failure", true),
            ("100", 5, "flakyFailure", false),
            ("100", 5, "none", false),
            ("0", 0, "", false),
        ] {
            let job = Job::new();
            // An earlier run's report says nothing of this one.
            let old = job.repo().join("target/nextest/ci");
            std::fs::create_dir_all(&old).unwrap();
            let report = |how: &str| {
                let inside = if how.is_empty() {
                    String::new()
                } else {
                    format!("<{how} message=\"m\" type=\"t\"/>")
                };
                format!(
                    "<testsuites><testsuite name=\"a::it\"><testcase name=\"x\" classname=\"a::it\">{inside}</testcase></testsuite></testsuites>"
                )
            };
            std::fs::write(old.join("junit.xml"), report("failure")).unwrap();
            let (bin, asked, later) = (job.dir.path().join("bin"), job.dir.path().join("asked"), job.dir.path().join("env"));
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::create_dir_all(job.dir.path().join("temp")).unwrap();
            paddock_testkit::exe::write_program(bin.join("cargo"), cargo).unwrap();
            let path = std::env::join_paths(
                std::iter::once(bin.clone()).chain(std::env::split_paths(&paddock_dev::process_env::var("PATH").unwrap())),
            )
            .unwrap();
            let first = "(binary_id(=a::it) & test(=x)) | (binary_id(=gone) & test(=y))";
            let mut c = job.ci(recorded);
            c.args(["failed-first", "--workspace", "w", "--first", first, "--filter", "test(x)"])
                .env("PATH", path)
                .env("ASKED", &asked)
                .env("ENDS", ends)
                .env("REPORT", report(how))
                .env("PADDOCK_BUILD_FOLDER", "")
                .env("GITHUB_ENV", &later);
            let out = c.output().unwrap();
            let said = format!("{}{}", text(&out.stdout), text(&out.stderr));
            assert_eq!(shell_code(out.status), code, "recorded {recorded}: {said}");
            let red = code == 5;
            let told = std::fs::read_to_string(&later).unwrap_or_default();
            assert_eq!(told.contains("PADDOCK_JOB_ABORTED=1"), stops, "{how}, {told:?}: {said}");
            assert_eq!(said.contains("::error::failed (exit 100): cargo nextest run"), red, "{said}");
            assert!(said.contains("gone y failed last time and is not in this leg"), "{said}");
            // nextest refuses a filter that names a program that is not there, so the tests of the earlier run never reach it unread.
            let asked = std::fs::read_to_string(&asked).unwrap();
            assert_eq!(asked.lines().count(), 3, "{asked}");
            assert!(!asked.contains("gone"), "{asked}");
        }
    }
}

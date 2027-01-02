//! Steps that a program runs in its own process ([`paddock_run::program::job`]): several at once, each with its own log, limits and end.
#![cfg(unix)]

use paddock_proc::ProcessId;
use paddock_run::capture::read_end_of;
use paddock_run::launch::{By, LogFile, Own, Target};
use paddock_run::program::{Around, Job, job};
use paddock_run::programs::{Event, Id, Span};
use paddock_run::runner::{Given, Make, Over, RunOpts};
use paddock_run::safe::Argv;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Makes a command that runs in `dir`.
fn in_folder(dir: &Path) -> Make<'_> {
    Box::new(move |words| {
        let mut command = paddock_proc::command(&words[0]);
        command.args(&words[1..]).current_dir(dir);
        command
    })
}

/// An environment with a home of its own below `dir`, and `more`. Without the home, `run` would find the settings of whoever runs the tests.
fn environment(dir: &Path, more: &[(&str, &str)]) -> HashMap<String, String> {
    let mut env = paddock_testkit::home_env(&dir.join("home"));
    env.extend(
        more.iter()
            .map(|(name, value)| (name.to_string(), value.to_string())),
    );
    env
}

/// Runs `script` as the step `name` with its state below `dir`; its output is in `<dir>/<name>.txt` too.
fn shell(
    dir: &Path,
    name: &str,
    script: &str,
    opts: RunOpts,
    stop: &(dyn Fn() -> Option<i32> + Sync),
) -> (Over, String) {
    let around = Around {
        state: Some(dir.join("state")),
        runs: Some(dir.join("runs")),
        ..Around::default()
    };
    let kept = dir.join(format!("{name}.txt"));
    let target: Arc<dyn Target> = Arc::new(LogFile::new(std::fs::File::create(&kept).unwrap()));
    let given = Given {
        argv: Argv::new(["sh", "-c", script]),
        command: in_folder(dir),
        target,
        started: None,
    };
    let over = job(
        Job {
            name,
            given,
            opts,
            row: Some(name),
        },
        &around,
        &environment(dir, &[]),
        stop,
    );
    (over, std::fs::read_to_string(kept).unwrap())
}

#[test]
fn two_steps_of_one_process_keep_their_own_log_end_and_place_and_a_stop_reaches_one() {
    let dir = tempfile::tempdir().unwrap();
    let stopped = AtomicBool::new(false);
    let (red, cut) = std::thread::scope(|s| {
        let cut = s.spawn(|| {
            let stop = || stopped.load(Ordering::SeqCst).then_some(143);
            shell(
                dir.path(),
                "cut",
                "echo it is on; exec sleep 600",
                RunOpts::default(),
                &stop,
            )
        });
        paddock_testkit::wait::wait_until("the other one runs", || {
            std::fs::read_to_string(dir.path().join("cut.txt"))
                .is_ok_and(|t| t.contains("it is on"))
        });
        let red = shell(
            dir.path(),
            "red",
            "echo a finding >&2; exit 3",
            RunOpts::default(),
            &|| None,
        );
        stopped.store(true, Ordering::SeqCst);
        (red, cut.join().unwrap())
    });
    let ends = [&red, &cut].map(|(o, _)| (o.end.exit, o.by));
    assert_eq!(ends, [(3, Some(By::Itself)), (143, Some(By::Stop(15)))]);
    for ((over, text), (own, other)) in [
        (&red, ("a finding", "it is on")),
        (&cut, ("it is on", "a finding")),
    ] {
        let log = over.log.as_ref().expect("a run log");
        let kept = std::fs::read_to_string(log).unwrap();
        assert!(kept.contains(own) && !kept.contains(other), "{kept}");
        // The lines about the step stand where its output stands.
        assert!(text.contains(own) && !text.contains(other), "{text}");
        assert!(
            text.contains(&format!("run log {}", log.display())),
            "{text}"
        );
        assert_eq!(read_end_of(log).unwrap().as_ref(), Some(&over.end));
    }
    // A step does not wait for a disk that is silent at its end; its mark goes when the disk answers.
    let running = dir.path().join("state/running");
    paddock_testkit::wait::wait_until("neither is left among the running steps", || {
        std::fs::read_dir(&running).unwrap().next().is_none()
    });
}

#[test]
fn a_step_is_ended_at_its_limit_when_it_is_still_or_never_starts() {
    let dir = tempfile::tempdir().unwrap();
    // clock: expires — `sleep 600`, which neither ends nor writes
    let brief = Some(Duration::from_millis(500));
    let limit = RunOpts {
        run_max: brief,
        ..RunOpts::default()
    };
    let still = RunOpts {
        stall: brief,
        ..RunOpts::default()
    };
    let run = |name: &str, opts| shell(dir.path(), name, "exec sleep 600", opts, &|| None).0;
    let (long, quiet) = (run("long", limit), run("quiet", still));
    assert_eq!((long.end.exit, long.by), (80, Some(By::Limit)));
    assert_eq!((quiet.end.exit, quiet.by), (81, Some(By::Still)));
    assert!(quiet.end.hung && !long.end.hung);
    let none = job(
        Job {
            name: "none",
            given: Given::of(&Argv::new([dir.path().join("none").display().to_string()])),
            opts: RunOpts::default(),
            row: None,
        },
        &Around {
            state: Some(dir.path().join("state")),
            ..Around::default()
        },
        &environment(dir.path(), &[]),
        &|| None,
    );
    assert_eq!((none.end.exit, none.by), (127, None), "{}", none.why);
}

/// The caller's answer stays the same once it was asked to stop: that is one stop, and the command has its time to clean up.
#[test]
fn a_stop_that_stays_asked_for_is_one_stop() {
    let dir = tempfile::tempdir().unwrap();
    let said = dir.path().join("on");
    let stop = || said.try_exists().unwrap().then_some(143);
    let script = "trap 'sleep 0.5; echo cleaned; exit 0' TERM; : > on; n=0; while [ $n -lt 2000 ]; do n=$((n+1)); sleep 0.05; done";
    let (over, text) = shell(dir.path(), "tidy", script, RunOpts::default(), &stop);
    assert_eq!((over.end.exit, over.by), (143, Some(By::Stop(15))));
    assert!(text.contains("cleaned"), "{text}");
}

/// `--low` reaches the command: whoever is told that it runs finds it lowered.
#[test]
fn a_low_step_runs_at_a_lower_priority() {
    use std::sync::atomic::AtomicI32;
    let dir = tempfile::tempdir().unwrap();
    let nice = |low: bool| {
        let seen = Arc::new(AtomicI32::new(-1));
        let found = Arc::clone(&seen);
        let given = Given {
            argv: Argv::new(["sleep", "600"]),
            command: in_folder(dir.path()),
            target: Arc::new(Own),
            started: Some(Box::new(move |id| {
                let pid = id.unwrap().pid() as libc::id_t;
                // SAFETY: getpriority takes two integers; the child is not reaped yet, so the pid is its own.
                let nice = unsafe { libc::getpriority(libc::PRIO_PROCESS, pid) };
                found.store(nice, Ordering::SeqCst);
            })),
        };
        let around = Around {
            state: Some(dir.path().join("state")),
            ..Around::default()
        };
        let opts = RunOpts {
            low,
            ..RunOpts::default()
        };
        let step = Job {
            name: "low",
            given,
            opts,
            row: None,
        };
        let stop = || (seen.load(Ordering::SeqCst) >= 0).then_some(143);
        job(step, &around, &environment(dir.path(), &[]), &stop);
        seen.load(Ordering::SeqCst)
    };
    // One that is lowered already (a niced test run) stays where it is.
    let usual = nice(false);
    assert_eq!(nice(true), usual.max(10));
}

/// Runs the shell's `script` below `dir` with no limit of the caller's own and `env` as the environment of the settings.
fn plain(
    dir: &Path,
    script: &str,
    target: Arc<dyn Target>,
    env: &[(&str, &str)],
    stop: &(dyn Fn() -> Option<i32> + Sync),
) -> Over {
    let given = Given {
        argv: Argv::new(["sh", "-c", script]),
        command: in_folder(dir),
        target,
        started: None,
    };
    let opts = RunOpts::default();
    let around = Around {
        state: Some(dir.join("state")),
        ..Around::default()
    };
    let step = Job {
        name: "plain",
        given,
        opts,
        row: None,
    };
    job(step, &around, &environment(dir, env), stop)
}

/// A caller that gives no limit for a still command gets the one of its kind or of the settings.
#[test]
fn a_still_step_is_ended_without_a_limit_of_the_callers() {
    let dir = tempfile::tempdir().unwrap();
    let env = [("DEVKIT_RUN_STALL", "0.5")];
    let over = plain(dir.path(), "exec sleep 60", Arc::new(Own), &env, &|| None);
    assert_eq!((over.end.exit, over.by), (81, Some(By::Still)));
}

/// Each heavy row of a push waits for room by itself, and a light one never does.
#[test]
fn each_heavy_step_of_a_program_waits_for_room() {
    let dir = tempfile::tempdir().unwrap();
    // Every machine is full by this limit. clock: expires — the longest wait for it
    let env = [
        ("DEVKIT_RUN_WAIT_IDLE", "101"),
        ("DEVKIT_RUN_WAIT_MAX", "0.2"),
    ];
    let env = environment(dir.path(), &env);
    let push = Around {
        state: Some(dir.path().join("state")),
        ..Around::default()
    };
    let waits = |name: &str, words: [&str; 2]| {
        let kept = dir.path().join(name);
        let given = Given {
            argv: Argv::new(words),
            command: Box::new(|_| paddock_proc::command("true")),
            target: Arc::new(LogFile::new(std::fs::File::create(&kept).unwrap())),
            started: None,
        };
        let step = Job {
            name,
            given,
            opts: RunOpts::default(),
            row: None,
        };
        let over = job(step, &push, &env, &|| None);
        let said = std::fs::read_to_string(kept).unwrap();
        assert_eq!(over.end.exit, 0, "{said}");
        said.contains("no room after")
    };
    let heavy = ["vitest", "run"];
    let rows = [
        waits("one", heavy),
        waits("light", ["cargo", "fmt"]),
        waits("two", heavy),
    ];
    assert_eq!(rows, [true, false, true]);
}

/// The limits and the mode that the program around `run` hands over reach the judge, and an end by the judge is an end as hung.
#[test]
fn a_step_that_the_judge_finds_stuck_is_ended_as_hung() {
    let dir = tempfile::tempdir().unwrap();
    let around = |ends: bool| Around {
        state: Some(dir.path().join("state")),
        runs: Some(dir.path().join("runs")),
        judge: Some(paddock_run::launch::Limits {
            // clock: expires — `sleep`, which neither works nor writes
            silence: Duration::from_secs(1),
            spin: paddock_testkit::HANG_GUARD,
            ends,
        }),
        ..Around::default()
    };
    // Its record is on, and the old detector is off: only the judge can end it.
    let env = [("DEVKIT_RECORD", "1"), ("DEVKIT_RUN_STALL", "0")];
    let env = environment(dir.path(), &env);
    let run = |ends: bool, words: [&str; 3]| {
        let kept = dir.path().join("said");
        let target = Arc::new(LogFile::new(std::fs::File::create(&kept).unwrap()));
        let given = Given {
            argv: Argv::new(words),
            command: in_folder(dir.path()),
            target,
            started: None,
        };
        let step = Job {
            name: "judged",
            given,
            opts: RunOpts::default(),
            row: None,
        };
        // The step goes on once the judge has said its line.
        let let_go = || {
            if std::fs::read_to_string(&kept)
                .unwrap()
                .contains("the judge only reports")
            {
                std::fs::write(dir.path().join("go"), "").unwrap();
            }
            None
        };
        let over = job(step, &around(ends), &env, &let_go);
        (over, std::fs::read_to_string(kept).unwrap())
    };
    let (over, said) = run(true, ["sh", "-c", "exec sleep 40"]);
    assert!(
        matches!(over.by, Some(By::Judge(_))),
        "{:?}: {said}",
        over.by
    );
    assert_eq!((over.end.exit, over.end.hung), (81, true), "{said}");
    assert!(
        said.contains("judged summary: exit 81") && said.contains(", hung"),
        "{said}"
    );
    // The same limits, and it only reports. The step is still between two looks for the file, and gives up after about a minute.
    let waits = "n=0; while [ ! -e go ]; do [ $n -lt 20 ] || exit 3; n=$((n+1)); sleep 3; done";
    let (over, said) = run(false, ["sh", "-c", waits]);
    assert_eq!((over.end.exit, over.end.hung), (0, false), "{said}");
    assert!(said.contains("the judge only reports"), "{said}");
}

/// The command has ended, and what it said is still being written for longer than a pipe may stay quiet: it is not lost.
#[test]
fn the_last_words_reach_a_slow_reader() {
    use std::sync::Mutex;
    use std::sync::atomic::AtomicU32;
    /// Writes a piece when the launcher has asked for a stop two hundred times, which it does once in each of its turns.
    #[derive(Default)]
    struct Late(AtomicU32, Mutex<Vec<u8>>);
    impl Target for Late {
        fn out(&self, piece: &[u8]) -> std::io::Result<()> {
            paddock_testkit::wait::wait_until("the launcher still waits", || {
                self.0.load(Ordering::SeqCst) >= 200
            });
            self.1.lock().unwrap().extend_from_slice(piece);
            Ok(())
        }
        fn err(&self, _: &[u8]) -> std::io::Result<()> {
            Ok(())
        }
        fn one_place(&self) -> bool {
            false
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let late = Arc::new(Late::default());
    let turn = || {
        late.0.fetch_add(1, Ordering::SeqCst);
        None
    };
    let target = Arc::clone(&late) as Arc<dyn Target>;
    let over = plain(dir.path(), "echo the end", target, &[], &turn);
    assert_eq!(over.end.exit, 0);
    assert_eq!(*late.1.lock().unwrap(), b"the end\n");
}

const INNER: &str = "JOB_TEST_INNER";

/// The caller has one standard input and may run several steps: none takes it, whatever the settings say.
#[test]
fn a_step_of_a_program_does_not_read_the_programs_input() {
    use std::io::Write;
    if let Ok(dir) = std::env::var(INNER) {
        let env = [("DEVKIT_RUN_STDIN", "inherit")];
        plain(
            Path::new(&dir),
            "echo \"read=[$(cat)]\"",
            Arc::new(Own),
            &env,
            &|| None,
        );
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut child = paddock_testkit::TestCommand::new(std::env::current_exe().unwrap())
        .args(["--exact", "--nocapture"])
        .arg("job::a_step_of_a_program_does_not_read_the_programs_input")
        .env(INNER, dir.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child.stdin.take().unwrap().write_all(b"typed");
    let out = child.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("read=[]"), "{said}");
}

/// What a record says of the step's run comes from the environment that the caller handed over, never from this process's: its session, the
/// step above it and its purpose, a secret of that environment taken out.
#[test]
fn a_recorded_step_says_what_the_environment_it_was_given_says() {
    let secret = ["quiet", "Harbour", "72"].concat();
    let above = Span::step(ProcessId::of(std::process::id()).unwrap(), 3);
    let dir = tempfile::tempdir().unwrap();
    let env = [
        ("DEVKIT_RECORD", "1"),
        ("DEVKIT_PARENT_ID", above.as_str()),
        ("DEVKIT_PURPOSE", &format!("a look at {secret} here")),
        ("AN_AGENTS_SESSION", "session-7"),
        ("NAS_PASSWORD", &secret),
    ];
    let env = environment(dir.path(), &env);
    let around = Around {
        state: Some(dir.path().join("state")),
        runs: Some(dir.path().join("runs")),
        session_var: Some("AN_AGENTS_SESSION".into()),
        ..Around::default()
    };
    let text = std::fs::File::create(dir.path().join("out.txt")).unwrap();
    let given = Given {
        argv: Argv::new(["sh", "-c", "exit 0"]),
        command: in_folder(dir.path()),
        target: Arc::new(LogFile::new(text)),
        started: None,
    };
    let over = job(
        Job {
            name: "one",
            given,
            opts: RunOpts::default(),
            row: None,
        },
        &around,
        &env,
        &|| None,
    );
    let record = paddock_run::capture::record_of(&over.log.unwrap());
    let run = std::fs::read_dir(&record).unwrap().next().unwrap().unwrap();
    let trace = run.file_name().to_string_lossy().into_owned();
    let read =
        paddock_run::programs::read::read_folder(&record, &Id::new(&trace).unwrap()).unwrap();
    let first = &read.parts().0[0].lines[0];
    let Event::StepStart(_, _, about) = &first.event else {
        panic!("not a start")
    };
    assert_eq!(about.session, Id::new("session-7"));
    assert_eq!(first.place.parent, Some(above));
    let purpose = about.purpose.as_ref().unwrap().as_str();
    assert!(
        purpose.starts_with("a look at") && !purpose.contains(&secret),
        "{purpose}"
    );
}

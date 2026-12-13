//! The engine's three ways of not looking (ER-33), each typed and none a pass: a needed input that cannot be read (`not measured`, with
//! its cause and next step), a check that panics (`check broken`, the rest of the run goes on) and, as the control, a check that can
//! read everything and is clean. Whatever a check returns after a failed read, the host turns the run into `not measured`.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::check::config::Config;
use paddock_dev::check::outcome::Outcome;
use paddock_dev::check::record::Precondition;
use paddock_dev::check::tree::Tree;
use paddock_dev::check::{Check, CheckOutput, Control, Ctx, RunOptions, run_checks_with_threads};

/// What the stub does on the real tree (on its control tree it always reads and finds nothing).
#[derive(Clone, Copy)]
enum Do {
    /// Reads `needed.toml` through the helper, ignores a failure and claims to have completed with no finding: a pass if the host let it.
    ReadNeededAndIgnoreFailure,
    /// Panics.
    Panic,
    /// Looks at one file and is clean.
    Clean,
}

struct Stub {
    id: &'static str,
    action: Do,
}

impl Check for Stub {
    fn id(&self) -> &'static str {
        self.id
    }
    fn rule(&self) -> u32 {
        1
    }
    fn title(&self) -> &'static str {
        "outcome stub"
    }
    fn control(&self) -> Control {
        Control {
            files: vec![("control/x.rs", "x")],
            expect: vec![],
        }
    }
    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let on_control = ctx.files().iter().any(|f| f == "control/x.rs");
        if !on_control {
            match self.action {
                Do::Panic => panic!("the stub crashed"),
                Do::ReadNeededAndIgnoreFailure => {
                    let _ = ctx.read_needed("needed.toml");
                }
                Do::Clean => {}
            }
        }
        CheckOutput {
            findings: Vec::new(),
            probes: 1,
            completed: true,
            precondition: Precondition {
                met: true,
                detail: "stub".into(),
            },
        }
    }
}

fn options(root: &std::path::Path, ids: &[&str]) -> RunOptions {
    RunOptions {
        root: root.to_path_buf(),
        config: Config::bare("paddock"),
        scope: None,
        only: Some(ids.iter().map(|s| s.to_string()).collect()),
        files: None,
        today: "2026-12-11".into(),
        base_ref: Some("origin/main".into()),
        ci: Some(false),
    }
}

fn run(dir: &std::path::Path, stubs: Vec<Stub>, threads: usize) -> paddock_dev::check::RunResult {
    let ids: Vec<&str> = stubs.iter().map(|s| s.id).collect();
    let reg: Vec<Box<dyn Check>> = stubs.into_iter().map(|s| Box::new(s) as Box<dyn Check>).collect();
    run_checks_with_threads(
        &Tree::open(dir),
        &options(dir, &ids),
        &reg,
        paddock_approvals::Stage::Landing,
        Some(threads),
    )
    .unwrap()
}

fn tree(with_needed: bool) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("a.rs"), "x").unwrap();
    if with_needed {
        std::fs::write(d.path().join("needed.toml"), "k = 1\n").unwrap();
    }
    d
}

fn outcomes_of(r: &paddock_dev::check::RunResult, id: &str) -> Vec<Option<Outcome>> {
    r.findings.iter().filter(|f| f.check == id).map(|f| f.outcome).collect()
}

/// A needed file that cannot be read: `not measured`, an error no waiver covers, naming the file, the cause and the next step, even
/// though the check itself returned "completed, nothing found". The same check on a tree that has the file is a pass (the control).
#[test]
fn a_needed_input_that_cannot_be_read_is_not_measured_whatever_the_check_returns() {
    let broken = tree(false);
    let r = run(
        broken.path(),
        vec![Stub {
            id: "N1",
            action: Do::ReadNeededAndIgnoreFailure,
        }],
        1,
    );
    assert_eq!(outcomes_of(&r, "N1"), vec![Some(Outcome::NotMeasured)], "{:?}", r.findings);
    assert_eq!(r.errors(), 1);
    let message = &r.findings.iter().find(|f| f.check == "N1").unwrap().message;
    assert!(message.contains("needed.toml could not be read"), "{message}");
    assert!(message.contains("next step: restore needed.toml"), "{message}");
    assert!(
        r.findings
            .iter()
            .all(|f| f.severity == paddock_dev::check::finding::Severity::Error)
    );

    let fine = tree(true);
    let r = run(
        fine.path(),
        vec![Stub {
            id: "N1",
            action: Do::ReadNeededAndIgnoreFailure,
        }],
        1,
    );
    assert!(
        r.findings.is_empty(),
        "control: with the file there the check is a pass: {:?}",
        r.findings
    );
}

/// A panic is `check broken`, its own check's, and the others of the run still run and report; on any thread count.
#[test]
fn a_panicking_check_is_check_broken_and_the_run_goes_on() {
    for threads in [1, 4] {
        let d = tree(true);
        let r = run(
            d.path(),
            vec![
                Stub {
                    id: "N1",
                    action: Do::Clean,
                },
                Stub {
                    id: "N2",
                    action: Do::Panic,
                },
                Stub {
                    id: "N3",
                    action: Do::Clean,
                },
            ],
            threads,
        );
        assert_eq!(
            outcomes_of(&r, "N2"),
            vec![Some(Outcome::CheckBroken)],
            "{threads} threads: {:?}",
            r.findings
        );
        assert!(
            outcomes_of(&r, "N1").is_empty() && outcomes_of(&r, "N3").is_empty(),
            "the others are clean: {:?}",
            r.findings
        );
        assert_eq!(r.runs.len(), 3, "every check has its record");
    }
}

/// Failed reads are attributed to the check that made them, with checks on several threads.
#[test]
fn failed_reads_belong_to_their_own_check_on_several_threads() {
    let d = tree(false);
    let r = run(
        d.path(),
        vec![
            Stub {
                id: "N1",
                action: Do::ReadNeededAndIgnoreFailure,
            },
            Stub {
                id: "N2",
                action: Do::Clean,
            },
            Stub {
                id: "N3",
                action: Do::ReadNeededAndIgnoreFailure,
            },
            Stub {
                id: "N4",
                action: Do::Clean,
            },
        ],
        4,
    );
    assert_eq!(outcomes_of(&r, "N1"), vec![Some(Outcome::NotMeasured)]);
    assert_eq!(outcomes_of(&r, "N3"), vec![Some(Outcome::NotMeasured)]);
    assert!(
        outcomes_of(&r, "N2").is_empty() && outcomes_of(&r, "N4").is_empty(),
        "{:?}",
        r.findings
    );
}

//! `ci step` in a repository that is not this one (`tests/fixtures/sample-repo`): its settings name the programs. What the views make of such a repository's runs is in `src/runs/sample_tests.rs`.
#![allow(clippy::unwrap_used)]

use paddock_run::programs::{About, Event, Id, read};

const SETTINGS: &str = include_str!("../fixtures/sample-repo/docs/runs.toml");

#[test]
fn a_step_of_another_repository_is_recorded_by_its_own_settings() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(repo.join("docs")).unwrap();
    std::fs::write(repo.join("docs/runs.toml"), SETTINGS).unwrap();
    let step = |script: &str| {
        let mut c = crate::dev_bin::command();
        c.args(["ci", "step", "--name", "Make the parts", "--kind", "installer", "--"]);
        c.args(["bash", "-c", script]).current_dir(&repo);
        c.env("GITHUB_JOB", "parts").env("GITHUB_RUN_ID", "3").env("DEVKIT_RECORD", "1");
        c.env("RUNNER_TEMP", dir.path().join("temp"));
        c.env("GITHUB_SHA", "5a".repeat(20))
            .env("DEVKIT_PURPOSE", "a trial of the parts")
            .env("DEVKIT_REPEATS", "ci-2");
        c.output().unwrap()
    };
    let out = step("true");
    assert!(out.status.success(), "{out:?}");
    let out = step("exit 3");
    assert_eq!(out.status.code(), Some(3));
    let run = read::read_folder(&dir.path().join("temp/job-record"), &Id::new("ci-3-1-parts").unwrap()).unwrap();
    assert_eq!((run.steps.len(), run.refused.len()), (2, 0));
    for step in &run.steps {
        let Event::StepStart(start, _, about) = &step.lines[0].event else {
            panic!("not a start")
        };
        // bash is one of our own tools and none of theirs.
        assert_eq!(start.program.as_str(), "other");
        let About {
            purpose,
            repeats,
            commit,
            host,
            session,
        } = about;
        assert_eq!(purpose.as_ref().unwrap().as_str(), "a trial of the parts");
        assert_eq!(repeats.as_ref().unwrap().as_str(), "ci-2");
        assert_eq!(commit.as_ref().unwrap().as_str(), "5a".repeat(20));
        assert!(host.as_ref().unwrap().cores.is_ok_and(|n| n > 0) && session.is_none());
    }
}

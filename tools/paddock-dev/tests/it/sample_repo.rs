//! `ci step` in a repository that is not this one (`tests/fixtures/sample-repo`): its settings name the programs, its files are what the step
//! makes. What the views make of such a repository's runs is in `src/runs/sample_tests.rs`.
#![allow(clippy::unwrap_used)]

use paddock_run::programs::{About, Event, Fact, Id, Made, Missing, read};

const SETTINGS: &str = include_str!("../fixtures/sample-repo/docs/runs.toml");

#[test]
fn a_step_of_another_repository_is_recorded_by_its_own_settings() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(repo.join("docs")).unwrap();
    std::fs::create_dir_all(repo.join("out")).unwrap();
    std::fs::write(repo.join("docs/runs.toml"), SETTINGS).unwrap();
    let step = |script: &str, made: &str| {
        let mut c = crate::dev_bin::command();
        c.args([
            "ci",
            "step",
            "--name",
            "Make the parts",
            "--kind",
            "installer",
            "--made",
            made,
            "--",
        ]);
        c.args(["bash", "-c", script]).current_dir(&repo);
        c.env("GITHUB_JOB", "parts").env("GITHUB_RUN_ID", "3").env("DEVKIT_RECORD", "1");
        c.env("RUNNER_TEMP", dir.path().join("temp"));
        c.env("GITHUB_SHA", "5a".repeat(20))
            .env("DEVKIT_PURPOSE", "a trial of the parts")
            .env("DEVKIT_REPEATS", "ci-2");
        c.output().unwrap()
    };
    let out = step("printf 12345 > out/part-1.0.bin; printf 1 > out/other.txt", "out/part-*.bin");
    assert!(out.status.success(), "{out:?}");
    // A step that failed made nothing anybody should take.
    let out = step("printf 12345 > out/part-1.0.bin; exit 3", "out/part-*.bin");
    assert_eq!(out.status.code(), Some(3));
    let out = step("true", "out/none-*");
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success() && said.contains("this step made no file out/none-*"), "{said}");
    let run = read::read_folder(&dir.path().join("temp/job-record"), &Id::new("ci-3-1-parts").unwrap()).unwrap();
    assert_eq!((run.parts().0.len(), run.parts().1.len()), (3, 0));
    let mut made = Vec::new();
    for step in run.parts().0 {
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
        made.extend(step.lines.iter().filter_map(|l| match &l.event {
            Event::Fact(Fact::Output(Made::File { file, bytes, sha256 })) => Some((
                file.as_str().to_string(),
                bytes.unwrap(),
                sha256.as_ref().unwrap().as_str().to_string(),
            )),
            _ => None,
        }));
    }
    let sum = "5994471abb01112afcc18159f6cc74b4f511b99806da59b3caf5a9c173cacfc5";
    assert_eq!(made, [("part-1.0.bin".to_string(), 5, sum.to_string())]);
    let missed: Vec<(&str, Missing)> = run
        .parts()
        .0
        .iter()
        .flat_map(|s| &s.lines)
        .filter_map(|l| match &l.event {
            Event::Fact(Fact::Output(Made::Missed { asked, why })) => Some((asked.as_str(), *why)),
            _ => None,
        })
        .collect();
    assert_eq!(missed, [("out/none-*", Missing::NotThere)]);
}

/// What the wait for room could not do stands in the step's record: the runner's other jobs were not seen, and a late command that takes
/// no number of threads was left as it was.
#[cfg(unix)]
#[test]
fn a_late_step_that_saw_no_other_job_says_so_in_its_record() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(repo.join("docs")).unwrap();
    std::fs::write(repo.join("docs/runs.toml"), SETTINGS).unwrap();
    let mut c = crate::dev_bin::command();
    c.args(["ci", "step", "--name", "Test the parts", "--kind", "test", "--", "true"])
        .current_dir(&repo);
    c.env("GITHUB_JOB", "parts").env("GITHUB_RUN_ID", "3").env("DEVKIT_RECORD", "1");
    c.env("RUNNER_TEMP", dir.path().join("temp"));
    // A limit that no machine meets, and a short longest wait.
    c.env("DEVKIT_RUN_WAIT_MEMORY_GB", "4096").env("DEVKIT_RUN_WAIT_MAX", "1");
    c.env_remove("DEVKIT_RUN_DIR").env_remove("DEVKIT_RUN_ROOM");
    let out = c.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let run = read::read_folder(&dir.path().join("temp/job-record"), &Id::new("ci-3-1-parts").unwrap());
    let run = run.unwrap_or_else(|why| panic!("{why}: {out:?}"));
    let said: Vec<&str> = run
        .parts()
        .0
        .iter()
        .flat_map(|s| &s.lines)
        .filter_map(|l| match &l.event {
            Event::Fact(Fact::Service(s)) => Some(s.service.as_str()),
            _ => None,
        })
        .collect();
    assert!(said.contains(&"room-others") && said.contains(&"room-threads"), "{said:?} {out:?}");
}

/// A step that could not be recorded at all still shows where the record is read: not measured, with why, never nothing.
#[cfg(unix)]
#[test]
fn a_step_that_is_not_recorded_is_named_beside_the_records() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(repo.join("docs")).unwrap();
    std::fs::write(repo.join("docs/runs.toml"), "enabled = maybe\n").unwrap();
    let mut c = crate::dev_bin::command();
    c.args(["ci", "step", "--name", "Test the parts", "--", "true"]).current_dir(&repo);
    c.env("GITHUB_JOB", "parts").env("GITHUB_RUN_ID", "3").env("DEVKIT_RECORD", "1");
    c.env("RUNNER_TEMP", dir.path().join("temp"));
    let out = c.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let run = read::read_folder(&dir.path().join("temp/job-record"), &Id::new("ci-3-1-parts").unwrap());
    let run = run.unwrap_or_else(|why| panic!("{why}: {out:?}"));
    let [line] = run.parts().1 else { panic!("{:?}", run.parts().1) };
    assert!(
        line.starts_with("a step is not recorded: Test the parts: ") && line.contains("runs.toml"),
        "{line}"
    );
}

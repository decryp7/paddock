//! The troubleshooting log (rule 56): its form, the correlation id, and the time each phase took.

use crate::helpers::*;
#[cfg(unix)]
use paddock_run::launch::read_local;
use paddock_run::runner::{RunOpts, run};
use paddock_run::safe::Argv;

fn json(line: &str) -> serde_json::Value {
    serde_json::from_str(line).unwrap_or_else(|e| panic!("not JSON ({e}): {line}"))
}

#[test]
fn every_line_is_clef_with_the_run_id_as_session_id() {
    let rig = Rig::new();
    let a = rig.agent(11);
    let args = Argv::new(["true"]);
    assert_eq!(run(&a.h, req("A"), &args, RunOpts::default(), &|| None), 0);
    let lines = a.h.log.lines();
    assert!(lines.len() >= 3);
    for l in &lines {
        let v = json(l);
        assert!(
            v["@t"]
                .as_str()
                .is_some_and(|t| t.ends_with('Z') && t.contains('T')),
            "{l}"
        );
        assert!(v["@m"].is_string() && v["SourceContext"].is_string(), "{l}");
        assert_eq!(v["SessionId"], "run-11", "{l}");
        assert_eq!(v["Application"], "run");
        assert_eq!(v["ProcessId"], 11);
    }
    // and the same lines are in the file
    let file = std::fs::read_to_string(rig.root().join("log-11.clef")).unwrap();
    assert_eq!(file.lines().count(), lines.len());
}

/// Other messages send the reader to this log, so it does not go missing without a word.
#[test]
fn a_log_that_cannot_be_written_is_said_once_at_the_end() {
    let rig = Rig::new();
    let a = rig.agent(11);
    let args = Argv::new(["true"]);
    let told = || a.said().matches("is not whole").count();
    assert_eq!(run(&a.h, req("A"), &args, RunOpts::default(), &|| None), 0);
    assert_eq!(told(), 0, "the control");
    // A folder stands where the log should be.
    std::fs::remove_file(rig.root().join("log-11.clef")).unwrap();
    std::fs::create_dir(rig.root().join("log-11.clef")).unwrap();
    assert_eq!(run(&a.h, req("A"), &args, RunOpts::default(), &|| None), 0);
    assert_eq!(told(), 1, "{}", a.said());
}

/// A clean-up that could look at nothing said "old run logs removed", as one that worked.
#[test]
fn a_clean_up_that_fails_is_a_warning_and_no_success() {
    let args = Argv::new(["true"]);
    for (fails, words) in [
        (false, "old run logs removed"),
        (true, "the clean-up of the old run logs is not whole"),
    ] {
        let rig = Rig::new();
        let a = rig.agent(11);
        if fails {
            // A folder stands where the clean-up keeps its time.
            std::fs::create_dir_all(a.h.cfg.runs_dir().join(".last-clean")).unwrap();
        }
        assert_eq!(run(&a.h, req("A"), &args, RunOpts::default(), &|| None), 0);
        let said = || {
            let lines = a.h.log.lines();
            lines.into_iter().find(|l| l.contains("\"NotRemoved\""))
        };
        paddock_testkit::wait::wait_until("the clean-up is over", || said().is_some());
        let line = json(&said().unwrap());
        assert_eq!(line["@m"], words, "{line}");
        assert_eq!(line["@l"] == "Warning", fails, "{line}");
    }
}

#[test]
fn the_end_of_the_command_carries_its_duration() {
    let rig = Rig::new();
    let a = rig.agent(11);
    let args = Argv::new(["true"]);
    assert_eq!(run(&a.h, req("A"), &args, RunOpts::default(), &|| None), 0);
    let lines = a.h.log.lines();
    let end = lines
        .iter()
        .find(|l| l.contains("\"Phase\":\"run\""))
        .unwrap_or_else(|| panic!("no end in {lines:?}"));
    assert!(json(end)["DurationMs"].is_u64(), "{end}");
}

/// The record of a command on this machine holds a line that does it again: what `runs log` prints is that line, so the real `run` has to
/// write it and the line has to run.
#[cfg(unix)]
#[test]
fn a_recorded_command_leaves_a_line_that_does_it_again() {
    let rig = Rig::new();
    let mut cfg = rig.cfg();
    cfg.record = true;
    let a = rig.agent_with(11, cfg);
    // A link to `echo` under the name of a program whose words may be shown: what runs says which words it got.
    let folder = rig.root().join("it's (here)");
    std::fs::create_dir_all(&folder).unwrap();
    let program = folder.join("cargo");
    std::os::unix::fs::symlink("/bin/echo", &program).unwrap();
    let words = ["nextest", "run", "-E", "not (test(/a$/) | test(b))"];
    let args = Argv::new([program.to_str().unwrap()].into_iter().chain(words));
    assert_eq!(run(&a.h, req("A"), &args, RunOpts::default(), &|| None), 0);

    let mut folders = vec![rig.root().to_path_buf()];
    let mut local = Vec::new();
    while let Some(dir) = folders.pop() {
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            if paddock_testkit::path::is_dir(e.path()) {
                folders.push(e.path());
            } else if e.file_name().to_string_lossy().starts_with("local-") {
                local.push(e.path());
            }
        }
    }
    assert_eq!(local.len(), 1, "{local:?}");
    let facts = read_local(&std::fs::read_to_string(&local[0]).unwrap());
    let line = facts
        .again
        .expect("the record says")
        .expect("there is a line");
    let again = paddock_testkit::TestCommand::new("sh")
        .args(["-c", &line])
        .output()
        .unwrap();
    assert!(again.status.success(), "{line}");
    assert_eq!(
        String::from_utf8_lossy(&again.stdout),
        words.join(" ") + "\n",
        "{line}"
    );
}

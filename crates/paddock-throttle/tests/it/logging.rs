//! The troubleshooting log (rule 56): its form, the correlation id, and the time each phase took.

use crate::helpers::*;
use paddock_throttle::runner::{RunOpts, run};
use paddock_throttle::safe::Argv;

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
        assert_eq!(v["Application"], "throttle");
        assert_eq!(v["ProcessId"], 11);
    }
    // and the same lines are in the file
    let file = std::fs::read_to_string(rig.root().join("log-11.clef")).unwrap();
    assert_eq!(file.lines().count(), lines.len());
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

//! The queue status channel (`THROTTLE_STATUS_FILE`, `paddock_throttle::status`): a run appends queued, admitted and done to the file the
//! caller named, and a caller that names none gets none. Fixture folders and fake clocks only (ER-14).
use crate::helpers::*;
use paddock_throttle::runner::{RunOpts, run};
use paddock_throttle::status::{self, Event};

fn events(path: &std::path::Path) -> Vec<Event> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(Event::parse)
        .collect()
}

#[test]
fn a_run_writes_queued_then_admitted_then_done_to_the_status_file() {
    let rig = Rig::new();
    let file = rig.root().join("row.queue.jsonl");
    let mut cfg = rig.cfg();
    cfg.status_file = Some(file.clone());
    let n = rig.agent_with(12, cfg);
    let args = paddock_throttle::safe::Argv::new(vec!["true".to_string()]);
    assert_eq!(run(&n.h, req("N"), &args, RunOpts::default(), &|| None), 0);
    let got = events(&file);
    let kinds: Vec<&str> = got
        .iter()
        .map(|e| match e {
            Event::Queued { .. } => "queued",
            Event::Admitted { .. } => "admitted",
            Event::Done { .. } => "done",
        })
        .collect();
    assert_eq!(kinds, ["queued", "admitted", "done"], "{got:?}");
    let s = status::read(&file).expect("the file reads");
    assert!(
        !s.is_waiting() && s.running == 0 && s.unreadable == 0,
        "{s:?}"
    );
}

#[test]
fn a_run_with_no_status_file_writes_none() {
    let rig = Rig::new();
    let n = rig.agent(12);
    let args = paddock_throttle::safe::Argv::new(vec!["true".to_string()]);
    assert_eq!(run(&n.h, req("N"), &args, RunOpts::default(), &|| None), 0);
    let stray: Vec<_> = std::fs::read_dir(rig.root())
        .expect("the lock folder")
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains("queue.jsonl"))
        .collect();
    assert!(stray.is_empty(), "{stray:?}");
}

#[test]
fn the_variable_names_the_file_through_the_settings() {
    let file = paddock_testkit::path::abs(["x", "row.queue.jsonl"]);
    let named = file.to_string_lossy().to_string();
    let (cfg, w) = paddock_throttle::config::Config::from_env(
        &|k| (k == status::STATUS_FILE_VAR).then(|| named.clone()),
        &paddock_throttle::places::Host::none(),
    );
    assert_eq!(cfg.status_file, Some(file));
    assert!(w.is_empty(), "{w:?}");
}

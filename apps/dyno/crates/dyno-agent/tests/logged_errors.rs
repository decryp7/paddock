#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Errors that change nothing for the person at once stand in the agent's log at least (ER-27, roadmap 937, 1201).

#[path = "common/agent_log.rs"]
mod agent_log;

use dyno_agent::cli::{ask, connect, run_job};
use dyno_agent::paths::Dirs;
use dyno_agent::Running;
use dyno_core::intel_lists::{IntelEdit, NewSource};
use dyno_core::jobs::JobSpec;
use dyno_core::protocol::{Message, Reply, Request};
use dyno_platform::fake::Fake;
use paddock_ipc::BodyPeer;
use std::time::Duration;

const NOT_SAVED: &str = "when lists were fetched is not saved";

struct Agent {
    running: Running,
    client: BodyPeer<Message>,
    _tmp: paddock_testkit::PrivateTemp,
}

/// An agent that can't save when it fetched its lists. A test goes nowhere near the internet, so each fetch ends with an error, and has a
/// time to save.
fn agent() -> Agent {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let dirs = Dirs::at(tmp.path().join("data"));
    // No file can take the place of a folder.
    std::fs::create_dir_all(dirs.intel_fetch_state()).unwrap();
    let fake = Fake::new();
    let running = Running::start(dirs.clone(), fake.platform(), Box::new(fake), Box::new(|_| Ok(()))).unwrap();
    Agent {
        running,
        client: connect(&dirs).unwrap().0,
        _tmp: tmp,
    }
}

impl Agent {
    fn edit(&self, edit: IntelEdit) {
        ask(&self.client, Request::IntelEdit { edit }).unwrap();
    }

    /// The id of the new list.
    fn add(&self, source: NewSource) -> String {
        self.edit(IntelEdit::AddList {
            name: "Feed".into(),
            source,
        });
        let Reply::Intel(intel) = ask(&self.client, Request::IntelStatus).unwrap() else {
            panic!("not the lists")
        };
        intel.lists[0].id.clone()
    }

    fn fetch(&self, spec: JobSpec) {
        assert!(run_job(&self.client, spec, Duration::from_secs(60)).is_err());
    }
}

/// How often the log says it by now.
fn said(words: &str) -> usize {
    agent_log::lines().iter().filter(|line| line.contains(words)).count()
}

#[test]
fn a_fetched_list_that_is_not_saved_is_in_the_log() {
    let _log = agent_log::on_failure();
    let agent = agent();
    let id = agent.add(NewSource::Url {
        url: "https://lists.example/feed.txt".into(),
        every_hours: None,
    });
    // A new list is fetched at once, so this one is the same job or the next.
    agent.fetch(JobSpec::UpdateList { id });
    assert!(said(NOT_SAVED) > 0);
}

#[test]
fn a_removed_list_whose_time_is_not_saved_is_in_the_log() {
    let _log = agent_log::on_failure();
    let agent = agent();
    let id = agent.add(NewSource::Manual { text: "192.0.2.1".into() });
    assert_eq!(said(NOT_SAVED), 0);
    agent.edit(IntelEdit::RemoveList { id });
    assert_eq!(said(NOT_SAVED), 1);
}

#[test]
fn fetched_location_databases_that_are_not_saved_are_in_the_log() {
    let _log = agent_log::on_failure();
    agent().fetch(JobSpec::UpdateGeo);
    assert_eq!(said(NOT_SAVED), 2, "one for each database");
}

#[test]
fn an_update_of_the_location_databases_that_does_not_start_is_in_the_log() {
    let _log = agent_log::on_failure();
    let agent = agent();
    agent.running.shared.stop_gate.close();
    ask(&agent.client, Request::GeoSummary).unwrap();
    assert_eq!(said("the update of the location databases was not started: Dyno is stopping"), 1);
}

//! `state.json`: when each schedule last ran, so timers survive restarts.
//! A missing file means "never ran". One that can't be used gives the last good copy or "never ran" and is never lost: a damaged one
//! is kept beside, a newer one and one that can't be read stay, and the agent doesn't save over them ([`VersionedFile`]).

use crate::run::RunStatus;
use paddock_env::VersionedFile;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub const STATE_VERSION: u32 = 1;
pub const STATE_FILE: &str = "state.json";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleState {
    #[serde(default)]
    pub last_run_ms: Option<i64>,
    #[serde(default)]
    pub last_status: Option<RunStatus>,
    #[serde(default)]
    pub last_run_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentState {
    #[serde(default)]
    pub schedules: BTreeMap<String, ScheduleState>,
}

/// The state file in `dir`. One value from the load to the last save: it refuses to write over a file that could not be used.
pub fn state_file(dir: &Path) -> VersionedFile<AgentState> {
    VersionedFile::new(dir.join(STATE_FILE), STATE_VERSION)
}

impl AgentState {
    pub fn get(&self, schedule: &str) -> ScheduleState {
        self.schedules.get(schedule).cloned().unwrap_or_default()
    }

    pub fn entry(&mut self, schedule: &str) -> &mut ScheduleState {
        self.schedules.entry(schedule.to_string()).or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_env::Problem;

    fn file(dir: &Path) -> VersionedFile<AgentState> {
        state_file(dir)
    }

    fn ran(ms: i64) -> AgentState {
        let mut s = AgentState::default();
        s.entry("nightly").last_run_ms = Some(ms);
        s.entry("nightly").last_status = Some(RunStatus::Ok);
        s
    }

    #[test]
    fn round_trip_and_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let loaded = file(dir.path()).load();
        assert_eq!((loaded.value, loaded.problem), (AgentState::default(), None));
        let s = ran(5);
        let sub = dir.path().join("sub");
        file(&sub).save(&s).unwrap();
        let back = file(&sub).load();
        assert_eq!((&back.value, back.problem), (&s, None));
        assert_eq!(back.value.get("nightly").last_run_ms, Some(5));
        assert_eq!(back.value.get("other"), ScheduleState::default());
    }

    #[test]
    fn a_state_damaged_twice_leaves_both_copies() {
        let dir = tempfile::tempdir().unwrap();
        let mut kept = Vec::new();
        for text in ["{ first", "{ second"] {
            std::fs::write(dir.path().join(STATE_FILE), text).unwrap();
            let loaded = file(dir.path()).load();
            assert_eq!(loaded.value, AgentState::default());
            let Some(Problem::Damaged { kept_as: Some(path), .. }) = loaded.problem else {
                panic!("{:?}", loaded.problem)
            };
            kept.push((path, text));
        }
        for (path, text) in kept {
            assert_eq!(std::fs::read_to_string(path).unwrap(), text);
        }
    }

    #[test]
    fn a_state_that_is_newer_or_cannot_be_read_stays_after_a_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(STATE_FILE);
        let newer = r#"{"version": 99}"#;
        std::fs::write(&path, newer).unwrap();
        let f = file(dir.path());
        assert!(matches!(f.load().problem, Some(Problem::Newer { found: 99, .. })));
        assert!(f.save(&ran(5)).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), newer);

        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        let f = file(dir.path());
        assert!(matches!(f.load().problem, Some(Problem::Unreadable { .. })));
        assert!(f.save(&ran(5)).is_err() && path.is_dir());
    }
}

//! What a CI job sees of the project: its files, and nothing of the machine where the work is done.
//!
//! A job has one checkout. It has no worktrees, no landings and no other branches, so asking its git would answer "none", and a page that says so
//! would be wrong. Each such question is answered "not known" with this reason.

use super::Machine;
use devkit_roadmap::{Branch, Line, Record, Seen, Sight, Text};

/// Why a question has no answer here.
const ELSEWHERE: &str = "only known on the machine where the work is done";

fn elsewhere<T>() -> Seen<T> {
    Err(ELSEWHERE.into())
}

/// The eyes of a CI job on its checkout of the project.
pub struct CiSight(Machine);

impl CiSight {
    /// `project` reads the checkout.
    pub fn new(project: Machine) -> CiSight {
        CiSight(project)
    }
}

impl Sight for CiSight {
    fn worktrees(&self) -> Seen<Vec<String>> {
        elsewhere()
    }

    fn landing(&self) -> Seen<Option<String>> {
        elsewhere()
    }

    fn holds(&self, _: &str, _: &str) -> Seen<bool> {
        elsewhere()
    }

    fn branches(&self) -> Seen<Vec<Branch>> {
        elsewhere()
    }

    fn unmerged(&self, _: &[String]) -> Seen<Vec<String>> {
        elsewhere()
    }

    /// A checkout of a part of the files would give a part of the lines.
    fn lines_with(&self, _: &[String], _: &[String]) -> Seen<Vec<Line>> {
        elsewhere()
    }

    fn records(&self, places: &[String]) -> (Vec<Text>, Vec<String>) {
        self.0.records(places)
    }

    /// The branches that change a record belong to the answer, and they are not here.
    fn record(&self, _: &str, _: &str) -> Seen<Record> {
        elsewhere()
    }

    fn land_command(&self, branch: &str) -> String {
        self.0.land_command(branch)
    }

    fn branches_command(&self) -> String {
        self.0.branches_command()
    }

    fn unread(&self) -> Vec<String> {
        vec![format!("what landed since the entries were last written ({ELSEWHERE})")]
    }
}

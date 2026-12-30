// ci-runs-reader: reads the pages of earlier green runs; it gives no pass/fail verdict on a commit
//! The earlier green runs of a run's workflow and their pages, asked for once and here alone, whoever wants to know something of them.

use super::report_file;
use crate::ci_runs::client::{Client, RunInfo};
use std::collections::BTreeMap;

/// How many green runs of the workflow are listed at most, for trials, pushes and parts stand between those that are looked for.
const AMONG: usize = 50;

/// What the server said so far.
pub struct EarlierPages<'r> {
    own: &'r RunInfo,
    green: Option<Result<Vec<RunInfo>, String>>,
    read: BTreeMap<u64, Result<Option<String>, String>>,
}

impl<'r> EarlierPages<'r> {
    /// Those before `own`; nothing is asked yet.
    pub fn of(own: &'r RunInfo) -> EarlierPages<'r> {
        EarlierPages {
            own,
            green: None,
            read: BTreeMap::new(),
        }
    }

    /// The runs, the newest first.
    pub fn green(&mut self, c: &mut Client<'_>) -> Result<Vec<RunInfo>, String> {
        let own = self.own;
        let asked = || c.green_before(own.workflow(), own.id, AMONG);
        self.green.get_or_insert_with(asked).clone()
    }

    /// The text of the page's file of `run`; `None` when it has none.
    pub fn text(&mut self, c: &mut Client<'_>, run: u64) -> Result<Option<&str>, String> {
        let asked = || {
            let file = c.run_file(run, report_file::NAME, report_file::MOST as u64)?;
            Ok(file.map(|f| String::from_utf8_lossy(&f).into_owned()))
        };
        let text = self.read.entry(run).or_insert_with(asked);
        text.as_ref().map(Option::as_deref).map_err(Clone::clone)
    }
}

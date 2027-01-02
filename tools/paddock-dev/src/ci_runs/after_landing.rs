// ci-runs-reader: where real Windows was last green and whether its newest run is red, never what may land
//! The run on real Windows after a landing (`windows-main.yml`; decided by the user, 2 January 2027, roadmap 2144): from which commit it
//! tests, and what its newest answer is. No landing waits for it and its red holds none: the nightly does that.

use super::client::{Client, RunInfo};
use super::dispatch_guards::{PAGES, on_branch};
use super::nightly_hold::{self, Ack, Hold, Nightly, is_a_night};
use crate::git::short;
use std::collections::BTreeMap;

/// Its workflow.
pub const WORKFLOW: &str = "windows-main.yml";

/// What such a run has to test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Since {
    /// The last commit that real Windows found good, and the run that says so; `None`: none among the newest runs, so everything is tested.
    pub green: Option<(String, u64)>,
    /// The landings after it, newest first: one line each, with its commit and its title.
    pub landings: Vec<String>,
}

impl Since {
    /// Why the run tests what it does, in one line.
    pub fn reason(&self) -> String {
        match &self.green {
            Some((sha, run)) => format!("what changed since real Windows was last green ({}, run {run})", short(sha)),
            None => "no green run on real Windows among main's newest runs: everything".into(),
        }
    }

    /// The landings that a red of this run can come from, for its page and its log.
    pub fn words(&self) -> String {
        let list: String = self.landings.iter().map(|l| format!("\n- {l}")).collect();
        format!("Real Windows tests {}. Landings since then, newest first:{list}", self.reason())
    }
}

/// Whether `r` ran on main and shows what real Windows says: this workflow's run, or a night, which tests Windows too.
fn speaks(r: &RunInfo) -> bool {
    on_branch(r, "main") && (r.workflow() == WORKFLOW || is_a_night(r.workflow()))
}

/// Looks for the newest green one. Green is only a run that ended well and tested all that it planned: a red one, a cancelled one, and one that
/// had nothing to do on Windows are passed over, and so is one of which nobody knows what it tested. `below(commit)` says whether the commit lies
/// below the one that is tested now.
pub fn since(
    client: &mut Client,
    below: &mut dyn FnMut(&str) -> Result<bool, String>,
    warn: &mut dyn FnMut(&str),
) -> Result<Since, String> {
    let mut out = Since {
        green: None,
        landings: Vec::new(),
    };
    for page in 1..=PAGES {
        let p = client.runs_page_where(page, "branch=main")?;
        let n = p.runs.len();
        for r in p.runs.iter().filter(|r| speaks(r)) {
            // A run of a commit that this one doesn't hold says nothing here: a landing that came meanwhile.
            // per-item: one question to git for each run since the last green one, few by nature.
            match below(&r.head_sha) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(why) => {
                    warn(&format!(
                        "::warning::run {} is left out, whether this commit holds its commit is not known: {why}",
                        r.id
                    ));
                    continue;
                }
            }
            if r.finished() && r.conclusion == "success" {
                match super::tested::everything(client, r) {
                    Ok(true) => {
                        out.green = Some((r.head_sha.clone(), r.id));
                        return Ok(out);
                    }
                    Ok(false) => {}
                    Err(why) => warn(&format!(
                        "::warning::run {} is no base for real Windows, what it tested is not known: {why}",
                        r.id
                    )),
                }
            }
            let line = format!("{} {}", short(&r.head_sha), r.title);
            if r.workflow() == WORKFLOW && !out.landings.contains(&line) {
                out.landings.push(line);
            }
        }
        if n < 50 {
            break;
        }
    }
    Ok(out)
}

/// The newest finished run that tested something, with its red jobs. One that had nothing to do on Windows is passed over, so it never hides the
/// red one before it. `Ok(None)`: none among the newest runs, or a night came after it: a green one has shown that Windows is good, and a red
/// scheduled one is told as the nightly's.
pub fn newest(client: &mut Client) -> Result<Option<Nightly>, String> {
    for page in 1..=PAGES {
        let p = client.runs_page_where(page, "branch=main")?;
        let n = p.runs.len();
        for r in p.runs.iter().filter(|r| speaks(r) && r.finished()) {
            if let Some(read) = nightly_hold::read_unless_nothing(client, r)? {
                if r.workflow() == WORKFLOW {
                    return Ok(Some(read));
                }
                // The nightly tells the red of a scheduled night only, so the red one that somebody started by hand ends nothing here.
                if read.red.is_empty() || r.event == "schedule" {
                    return Ok(None);
                }
            }
        }
        if n < 50 {
            break;
        }
    }
    Ok(None)
}

/// How many failed jobs of `newest` have no fix on its way, with the run; `None`: none. A fix is recorded as for the nightly
/// (`./dev ci nightly-ack "<job>" --run <id>`), and the jobs have the same names there, so one record counts for both.
pub fn open_reds(
    newest: Option<Nightly>,
    acks: &BTreeMap<String, Ack>,
    in_tree: &mut dyn FnMut(&str, &str) -> Result<bool, String>,
) -> Result<Option<(u64, usize)>, String> {
    let Some(n) = newest.filter(|n| !n.red.is_empty()) else {
        return Ok(None);
    };
    // Nothing failed in a cancelled job, so no fix can be asked for. It tested nothing either.
    let (cancelled, failed): (Vec<_>, Vec<_>) = n.red.into_iter().partition(|j| j.did_not_fail() && n.run == 0);
    match nightly_hold::judge_red("after a landing", n.run, &n.sha, n.created_ms, &failed, acks, in_tree) {
        Hold::Clear(_) if cancelled.is_empty() => Ok(None),
        Hold::Clear(_) => Err(format!(
            "run {} did not test everything, because {} of its jobs {} cancelled: {}. The next run after a landing, or the night, tests that again",
            n.run,
            cancelled.len(),
            if cancelled.len() == 1 { "was" } else { "were" },
            cancelled.iter().map(|j| j.name()).collect::<Vec<_>>().join(", ")
        )),
        Hold::Held { run, jobs, .. } => Ok(Some((run, jobs.len()))),
        Hold::NotMeasured(why) => Err(why),
    }
}

#[cfg(test)]
mod tests;

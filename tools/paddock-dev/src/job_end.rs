//! Whether a job of ci.yml did all its steps, in the job's own words (roadmap 1994, review 960). A job that has [`ABORTED`] set does nothing more:
//! its later steps are skipped, and the server lists a skipped step the same whether it had nothing to do or was cut off. So the job's last
//! step, which always runs (`./dev ci job-record write`), says which it was, in the job's log and in its record.
//!
//! Every reader of a green job asks this, whatever set the variable: a job that ended early shows nothing of the steps that it left out.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::log_text::plain;

/// The variable that the later steps of a job ask (conformance C117): `1` when they do nothing more.
pub const ABORTED: &str = paddock_ci_config::settings::PADDOCK_JOB_ABORTED.name;

/// The step of a job that writes its record, as the server lists it and as the runner heads its part of the log.
pub const RECORD_STEP: &str = "Run ./.gitea/actions/job-record";

/// What stands before the job's word.
const SAID: &str = "job end: ";
const WHOLE: &str = "whole, no step was left out by an early end";
const EARLY: &str = "early, its later steps were left out";

/// How a job ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// Nothing cut it short: a step that was skipped had nothing to do.
    Whole,
    /// It was ended early: its later steps did not run.
    Early,
    /// Its log doesn't say: its last step did not run or was not read, or a tool from before this module wrote it. Whether that is a fault is in the
    /// run's own plan: it says of each job whether the job tells its end (`run_scope::Expected::says_end`).
    NotSaid,
}

/// Whether this job was ended early.
pub fn is_early(get: &dyn Fn(&str) -> Option<String>) -> bool {
    get(ABORTED).as_deref() == Some("1")
}

/// The line for the job's log.
pub fn line(early: bool) -> String {
    format!("{SAID}{}\n", if early { EARLY } else { WHOLE })
}

/// What `log` says. A log holds what every program printed, so only the part of the job's record step counts.
pub fn read(log: &str) -> End {
    let begins = format!("::group::{RECORD_STEP}");
    let lines: Vec<String> = log.lines().map(plain).collect();
    let Some(from) = lines.iter().rposition(|l| *l == begins) else {
        return End::NotSaid;
    };
    match lines[from..].iter().find_map(|l| l.strip_prefix(SAID)) {
        Some(EARLY) => End::Early,
        Some(WHOLE) => End::Whole,
        _ => End::NotSaid,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_is_whole_or_ended_early_only_by_the_word_of_its_own_last_step() {
        let early = |v: Option<&str>| is_early(&|k| (k == "PADDOCK_JOB_ABORTED").then(|| v.map(String::from)).flatten());
        assert_eq!([early(Some("1")), early(Some("")), early(None)], [true, false, false]);
        let at = "2027-01-01T02:00:00.0000000Z ";
        let begins = format!("{at}::group::Run ./.gitea/actions/job-record\n");
        let log = |before: &str, after: &str| format!("{before}{begins}{at}job result record written: r.json\n{after}");
        let (whole, cut) = (format!("{at}{}", line(false)), format!("{at}{}", line(true)));
        for (text, end) in [
            (log("", &whole), End::Whole),
            (log("", &cut), End::Early),
            // What a program of an earlier step printed is no word of the job.
            (log(&whole, &cut), End::Early),
            (log(&whole, ""), End::NotSaid),
            (whole.clone(), End::NotSaid),
            (log("", &format!("{at}job end: other\n")), End::NotSaid),
            (String::new(), End::NotSaid),
        ] {
            assert_eq!(read(&text), end, "{text}");
        }
    }
}

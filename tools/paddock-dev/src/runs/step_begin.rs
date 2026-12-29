// ci-runs-reader: takes the client's type of a step; it asks no server
//! When the steps of a job really began. Pure.

use super::model::Micros;
use super::worklog::with_steps;
use crate::ci_runs::client::StepTimes;

/// How the runner writes the beginning of a step, or of a part of it, into the log.
const GROUP: &str = "::group::";
/// The first word of such a line, and of a step that has no name of its own.
const RUN: &str = "Run ";
/// The server gives whole seconds, so a step may begin up to this much after its time.
const ROUNDED: Micros = 1_000_000;
/// How late the server's time may be: 22 seconds were the most in the 466 steps of runs 13480 and 13367.
const LATE: Micros = 60_000_000;

/// The steps that did something, with the server's time of their beginning. Skipped ones, and those shorter than the server's second, say
/// nothing of what the job did.
pub fn worked(steps: &[StepTimes]) -> Vec<(Micros, String)> {
    let long = steps.iter().filter(|s| s.completed > s.started);
    long.filter_map(|s| Some((s.started?, s.name.clone()))).collect()
}

/// The lines of a job, by time, with a line for the beginning of each step.
pub struct WithSteps {
    /// The lines.
    pub lines: Vec<(Micros, String)>,
    /// When each step began, and its name.
    pub steps: Vec<(Micros, String)>,
}

/// Puts the steps in where the log shows their beginning: the server's time may be seconds late, and would put a step's first work into the step
/// before. A step whose line is not in the log keeps the server's time.
pub fn put_in(mut lines: Vec<(Micros, String)>, steps: &[(Micros, String)]) -> WithSteps {
    lines.sort_by_key(|(at, _)| *at);
    let mut before = Micros::MIN;
    let mut begun = Vec::new();
    for (at, name) in steps {
        let near = |g: Micros| g > before && g < at + ROUNDED && g >= at - LATE;
        // A step without a name of its own is called what its line says; the line of one with a name shows its script.
        let own = |l: &str| l.starts_with(RUN) && (!name.starts_with(RUN) || l == name);
        let own = |(g, l): &(Micros, String)| near(*g) && l.strip_prefix(GROUP).is_some_and(|l| own(l.trim_end()));
        let line = lines.iter().rposition(own);
        // The step stands for its line, which would say something else of the same moment.
        before = line.map_or(*at, |i| lines.remove(i).0).max(before);
        begun.push((before, name.clone()));
    }
    WithSteps {
        lines: with_steps(&lines, &begun),
        steps: begun,
    }
}

#[cfg(test)]
mod tests {
    use super::super::worklog::{Kinds, split};
    use super::*;

    const S: Micros = 1_000_000;

    fn begin(lines: &[(Micros, &str)], steps: &[(&str, Micros, Micros)]) -> WithSteps {
        let lines: Vec<(Micros, String)> = lines.iter().map(|(t, l)| (*t, (*l).to_string())).collect();
        let step = |(name, from, to): &(&str, Micros, Micros)| StepTimes {
            name: (*name).into(),
            conclusion: "success".into(),
            started: Some(from * S),
            completed: Some(to * S),
        };
        let steps: Vec<StepTimes> = steps.iter().map(step).collect();
        put_in(lines, &worked(&steps))
    }

    fn names(job: &WithSteps) -> Vec<(Micros, &str)> {
        job.steps.iter().map(|(t, n)| (*t, n.as_str())).collect()
    }

    /// Run 13367, job 94348: the server has `Tests` begin 2.2 s late, and the build that it starts with prints its one line before that.
    #[test]
    fn a_step_begins_where_the_log_shows_it() {
        let job = begin(
            &[
                (10 * S, "::group::Run ./tools"),
                (24 * S, "::group::Run the script of the tests"),
                (26 * S, "  Building a"),
                (60 * S + 200_000, "::group::Run ./save"),
            ],
            &[
                ("Run ./tools", 10, 27),
                ("skipped", 27, 27),
                ("Tests", 27, 60),
                ("Run ./save", 60, 70),
            ],
        );
        let want = [(10 * S, "Run ./tools"), (24 * S, "Tests"), (60 * S + 200_000, "Run ./save")];
        assert_eq!(names(&job), want);
        let kinds = [
            ("build", r"^\s+Building"),
            ("save", "^::step::Run ./save"),
            ("get", "^::group::Run ./"),
        ];
        let kinds = Kinds::new(&kinds.map(|(k, p)| (k.into(), p.into())));
        let took = split(&job.lines, &kinds, 10 * S, 80 * S);
        assert_eq!(took["build"], 34 * S + 200_000, "the build lasts to the next step: {took:?}");
        assert_eq!(took["save"], 20 * S - 200_000, "the step says what it is, not its line: {took:?}");
    }

    /// Run 11693, job 86322: the log has no line of the last step, and the nearest one is a part of the step before, five minutes earlier.
    #[test]
    fn a_step_whose_line_is_missing_keeps_the_servers_time() {
        let lines = [
            (10 * S, "::group::Run ./bundle"),
            (12 * S, "::group::Run ./part"),
            (14 * S, "::group::npm ci"),
        ];
        let job = begin(&lines, &[("Run ./bundle", 10, 40), ("Run ./record", 40, 41)]);
        assert_eq!(names(&job), [(10 * S, "Run ./bundle"), (40 * S, "Run ./record")]);
        let job = begin(&lines, &[("Run ./bundle", 10, 400), ("Named", 400, 401)]);
        assert_eq!(names(&job)[1], (400 * S, "Named"), "too long ago to be its own");
        let job = begin(&lines[..1], &[("Run ./bundle", 10, 30), ("Named", 30, 31)]);
        assert_eq!(names(&job)[1], (30 * S, "Named"), "the line of the step before is not its own");
    }
}

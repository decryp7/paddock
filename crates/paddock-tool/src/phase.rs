//! A timed phase per step (ADR 0022 G.5): `Phase started` / `finished` / `failed` for the log, and one terminal line per phase
//! (`devkit: plan: ok in 1.2 s`). The clock is passed in (pure core), so a test never waits.

use paddock_cli::CliError;
use std::time::Duration;

/// How a phase ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhaseEnd {
    /// It finished.
    Ok,
    /// It failed, with the error text.
    Failed(String),
}

/// One finished phase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhaseRecord {
    /// The phase name.
    pub name: String,
    /// How long it took.
    pub elapsed: Duration,
    /// How it ended.
    pub end: PhaseEnd,
}

/// `1.2 s` from a second up, `340 ms` below.
pub fn format_elapsed(d: Duration) -> String {
    if d >= Duration::from_secs(1) {
        format!("{:.1} s", d.as_secs_f64())
    } else {
        format!("{} ms", d.as_millis())
    }
}

/// The phases of one run, in order.
pub struct Phases<'c> {
    tool: String,
    clock: Box<dyn FnMut() -> Duration + 'c>,
    done: Vec<PhaseRecord>,
    quiet: bool,
    lines: Vec<String>,
}

impl<'c> Phases<'c> {
    /// Phases for `tool` read from `clock` (time since some fixed point). `quiet` keeps the terminal lines out of [`Phases::take_lines`].
    pub fn new(tool: &str, quiet: bool, clock: impl FnMut() -> Duration + 'c) -> Phases<'c> {
        Phases {
            tool: tool.to_string(),
            clock: Box::new(clock),
            done: Vec::new(),
            quiet,
            lines: Vec::new(),
        }
    }

    /// Runs one phase, records it and its terminal line, and returns what it returned. A failure keeps its error and cause.
    pub fn run<T>(
        &mut self,
        name: &str,
        f: impl FnOnce() -> Result<T, CliError>,
    ) -> Result<T, CliError> {
        let start = (self.clock)();
        let result = f();
        let elapsed = (self.clock)().saturating_sub(start);
        let end = match &result {
            Ok(_) => PhaseEnd::Ok,
            Err(e) => PhaseEnd::Failed(e.message.clone()),
        };
        if !self.quiet || matches!(end, PhaseEnd::Failed(_)) {
            let verdict = match &end {
                PhaseEnd::Ok => "ok".to_string(),
                PhaseEnd::Failed(_) => "failed".to_string(),
            };
            self.lines.push(format!(
                "{}: {name}: {verdict} in {}",
                self.tool,
                format_elapsed(elapsed)
            ));
        }
        self.done.push(PhaseRecord {
            name: name.to_string(),
            elapsed,
            end,
        });
        result
    }

    /// The finished phases.
    pub fn records(&self) -> &[PhaseRecord] {
        &self.done
    }

    /// The terminal lines so far (and forgets them).
    pub fn take_lines(&mut self) -> Vec<String> {
        std::mem::take(&mut self.lines)
    }

    /// The run summary for the log and `$GITHUB_STEP_SUMMARY`: every phase, its result and duration, and the failed ones' causes.
    pub fn summary(&self, log_path: Option<&str>) -> String {
        let mut s = format!("{} summary\n", self.tool);
        for r in &self.done {
            match &r.end {
                PhaseEnd::Ok => s.push_str(&format!(
                    "- {}: ok in {}\n",
                    r.name,
                    format_elapsed(r.elapsed)
                )),
                PhaseEnd::Failed(w) => s.push_str(&format!(
                    "- {}: failed in {}: {w}\n",
                    r.name,
                    format_elapsed(r.elapsed)
                )),
            }
        }
        if let Some(p) = log_path {
            s.push_str(&format!("log: {p}\n"));
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ticking(step_ms: u64) -> impl FnMut() -> Duration {
        let mut t = 0;
        move || {
            t += step_ms;
            Duration::from_millis(t)
        }
    }

    #[test]
    fn a_phase_prints_one_line_with_its_measured_time_and_keeps_a_failure_cause() {
        let mut p = Phases::new("devkit", false, ticking(1200));
        assert_eq!(p.run("plan", || Ok::<_, CliError>(7)).unwrap(), 7);
        let e = p
            .run("build", || {
                Err::<(), _>(CliError::failure("compile failed"))
            })
            .unwrap_err();
        assert_eq!(e.message, "compile failed");
        assert_eq!(
            p.take_lines(),
            [
                "devkit: plan: ok in 1.2 s",
                "devkit: build: failed in 1.2 s"
            ]
        );
        let s = p.summary(Some("/l/devkit.log"));
        assert!(
            s.contains("- plan: ok in 1.2 s")
                && s.contains("- build: failed in 1.2 s: compile failed")
                && s.contains("log: /l/devkit.log"),
            "{s}"
        );
        assert_eq!(p.records().len(), 2);
    }

    #[test]
    fn quiet_hides_a_good_phase_never_a_failed_one_and_short_times_are_milliseconds() {
        let mut p = Phases::new("t", true, ticking(340));
        let _ = p.run("a", || Ok::<_, CliError>(()));
        let _ = p.run("b", || Err::<(), _>(CliError::failure("x")));
        assert_eq!(p.take_lines(), ["t: b: failed in 340 ms"]);
        assert!(p.take_lines().is_empty());
    }
}

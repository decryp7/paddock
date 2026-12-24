//! The sinks built now: the run log and the stall report. (Output capture is a later sink of the same stream.)

use crate::clock::Clock;
use crate::front::event::{RunEvent, Sink};
use crate::log::{Field, Logger};
use crate::mask::Secrets;
use crate::safe::Safe;
use crate::timefmt::{day_text, rfc3339_micros};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The folder of the shim's run log under `run`'s runs folder: `<runs>/front/<day>.log`, one line per run.
pub const AGENT: &str = "front";

/// The record of one event: `<time> front tool=cargo project=shop start=<time> duration_ms=1234 exit=0`. A command line is never
/// in it (ER-27: arguments can carry secrets, and the tool and the project say what ran). `None` for an event the run log does not keep.
pub fn run_log_line(e: &RunEvent<'_>, now_us: u64) -> Option<String> {
    match e {
        RunEvent::Started { .. } => None,
        RunEvent::Ended {
            tool,
            project,
            start_us,
            duration,
            code,
        } => Some(format!(
            "{} front tool={tool} project={project} start={} duration_ms={} exit={code}",
            rfc3339_micros(now_us),
            rfc3339_micros(*start_us),
            duration.as_millis()
        )),
        RunEvent::Stalled {
            tool,
            project,
            quiet,
            pid,
            ends,
        } => Some(format!(
            "{} front-stall tool={tool} project={project} quiet_s={} pid={pid} ends={ends}",
            rfc3339_micros(now_us),
            quiet.as_secs()
        )),
    }
}

/// Appends [`run_log_line`]s to `<runs>/front/<day>.log` and mirrors them into `run`'s troubleshooting log.
pub struct RunLogSink {
    runs: PathBuf,
    clock: Arc<dyn Clock>,
    log: Arc<Logger>,
    secrets: Secrets,
}

impl RunLogSink {
    /// A sink writing under `runs` (`run`'s runs folder).
    pub fn new(
        runs: &Path,
        clock: Arc<dyn Clock>,
        log: Arc<Logger>,
        secrets: Secrets,
    ) -> RunLogSink {
        RunLogSink {
            runs: runs.to_path_buf(),
            clock,
            log,
            secrets,
        }
    }

    fn append(&self, line: &Safe) -> std::io::Result<()> {
        let dir = self.runs.join(AGENT);
        std::fs::create_dir_all(&dir)?;
        let file = dir.join(format!("{}.log", day_text(self.clock.now_secs())));
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(file)?;
        // One write for the line and its end: the commands of many callers share the day's file.
        f.write_all(format!("{line}\n").as_bytes())
    }
}

impl Sink for RunLogSink {
    fn event(&mut self, e: &RunEvent<'_>) {
        let Some(line) = run_log_line(e, self.clock.now_micros()) else {
            return;
        };
        let line = self.secrets.own(&line);
        // The run is never failed by its record: a write error is logged and the run goes on.
        if let Err(err) = self.append(&line) {
            self.log.warn(
                "run.shim",
                "could not write the run log line",
                &[
                    ("Error", Field::from(self.secrets.own(&err.to_string()))),
                    (
                        "Folder",
                        Field::from(self.secrets.own(&self.runs.join(AGENT).to_string_lossy())),
                    ),
                ],
            );
        }
        self.log.info("run.shim", line, &[]);
    }
}

/// Says a stall on the terminal (standard error, where the user is) and logs it. Nothing else is said by the shim.
pub struct StallReport {
    say: Box<dyn Fn(&str)>,
    log: Arc<Logger>,
    secrets: Secrets,
}

impl StallReport {
    /// A report that speaks through `say`.
    pub fn new(say: Box<dyn Fn(&str)>, log: Arc<Logger>, secrets: Secrets) -> StallReport {
        StallReport { say, log, secrets }
    }
}

impl Sink for StallReport {
    fn event(&mut self, e: &RunEvent<'_>) {
        let RunEvent::Stalled {
            tool,
            project,
            quiet,
            pid,
            ends,
        } = e
        else {
            return;
        };
        let what = if *ends {
            "ending it"
        } else {
            "not ending it (DEVKIT_FRONT_STALL_ACTION=end would)"
        };
        let msg = format!(
            "{tool} ({project}, pid {pid}) used no CPU for {} s and may be stuck; {what}",
            quiet.as_secs()
        );
        (self.say)(&msg);
        self.log.warn(
            "run.shim",
            self.secrets.own(&msg),
            &[
                ("QuietSeconds", Field::from(quiet.as_secs())),
                ("Pid", Field::from(*pid)),
            ],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn an_ended_run_is_one_line_with_the_tool_project_start_duration_and_exit() {
        let e = RunEvent::Ended {
            tool: "cargo",
            project: "shop",
            start_us: 1_000_000,
            duration: Duration::from_millis(1234),
            code: 101,
        };
        let l = run_log_line(&e, 3_000_000).unwrap();
        assert!(l.contains("front tool=cargo project=shop "), "{l}");
        assert!(l.contains("duration_ms=1234 exit=101"), "{l}");
        assert!(l.starts_with("1970-01-01T00:00:03"), "{l}");
        assert!(!l.contains('\n'));
    }

    #[test]
    fn a_stall_is_a_line_and_a_start_is_none() {
        let s = RunEvent::Stalled {
            tool: "npm",
            project: "p",
            quiet: Duration::from_secs(600),
            pid: 7,
            ends: false,
        };
        assert!(
            run_log_line(&s, 0)
                .unwrap()
                .contains("front-stall tool=npm project=p quiet_s=600 pid=7 ends=false")
        );
        assert!(
            run_log_line(
                &RunEvent::Started {
                    tool: "npm",
                    project: "p",
                    start_us: 0
                },
                0
            )
            .is_none()
        );
    }

    /// The commands of many callers share one day file: each line stays its own.
    #[test]
    fn lines_appended_at_the_same_time_stay_whole() {
        let dir = tempfile::tempdir().unwrap();
        let clock: Arc<dyn Clock> = Arc::new(crate::clock::SystemClock);
        let log = Arc::new(Logger::new(
            "r-1".into(),
            1,
            Arc::clone(&clock),
            None,
            false,
        ));
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    let sink = RunLogSink::new(
                        dir.path(),
                        Arc::clone(&clock),
                        Arc::clone(&log),
                        Secrets::default(),
                    );
                    for _ in 0..200 {
                        sink.append(&Safe::from("one line")).unwrap();
                    }
                });
            }
        });
        let day = day_text(clock.now_secs());
        let said =
            std::fs::read_to_string(dir.path().join(AGENT).join(format!("{day}.log"))).unwrap();
        assert_eq!(said.lines().filter(|l| *l == "one line").count(), 8 * 200);
        assert_eq!(said.lines().count(), 8 * 200);
    }
}

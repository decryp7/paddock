//! `stop-all`: the command around `paddock_proc::installed::stop_all` (ADR 0053 section 3). The stopping is
//! `paddock-proc`'s (plan S1); this module builds the image list, runs the port, logs every process acted on and maps the
//! report to the exit code.

use crate::exit::Exit;
use crate::log::{ProcessRecord, Sink};

/// `paddock-setup.exe` itself is always in the list (a hand-off that is still exiting); the stopper never ends its own pid.
pub const SELF_IMAGE: &str = "paddock-setup.exe";

/// What the stopper found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StopReport {
    /// Every process acted on or skipped.
    pub processes: Vec<ProcessRecord>,
    /// The listed programs that still run or could not be looked at, each with its process number, its session and the reason.
    pub still_running: Vec<String>,
    /// Why a step failed (Restart Manager, the privilege): logged as they are, with the error code.
    pub notes: Vec<String>,
}

#[cfg(has_proc_installed)]
impl StopReport {
    /// What the stopper did, for the log and the exit code. `Err` with its reasons when nobody could say what runs: that is a failure,
    /// never "nothing runs" and never "still running".
    pub fn of(report: &paddock_proc::installed::StopReport) -> Result<StopReport, String> {
        use paddock_proc::installed::{Action, Outcome};
        let notes: Vec<String> = [
            &report.table_error,
            &report.restart_manager_error,
            &report.privilege_error,
        ]
        .into_iter()
        .flatten()
        .map(ToString::to_string)
        .collect();
        if !report.looked() {
            return Err(notes.join("; "));
        }
        let processes = report.actions.iter().map(|a| ProcessRecord {
            image: a.image.clone(),
            pid: a.id.map(|i| i.pid()),
            started_ms: a.id.map(|i| i.started().as_micros() / 1000),
            session: a.session,
            // S1 stops by handle only (8e3ee63a9): there is no method to report.
            method: "by-handle".into(),
            outcome: match &a.outcome {
                Outcome::Ended => "ended".into(),
                Outcome::Skipped(why) => format!("skipped: {why}"),
                Outcome::Failed(why) => format!("failed: {why}"),
            },
        });
        // A name without a reason still counts: the exit code comes from this list.
        let told = |image: &str| {
            let failed = |a: &&Action| matches!(a.outcome, Outcome::Failed(_));
            let mut told = report.actions.iter().filter(failed);
            told.any(|a| a.image.eq_ignore_ascii_case(image))
        };
        let untold = report.still_running.iter().filter(|i| !told(i)).cloned();
        let still_running = report.actions.iter().filter_map(|a| {
            let Outcome::Failed(why) = &a.outcome else {
                return None;
            };
            let id = a.id.map(|i| i.pid().to_string());
            let session = a.session.map(|s| s.to_string());
            let known = |n: Option<String>| n.unwrap_or_else(|| "not known".into());
            Some(format!(
                "{} (process {}, session {}): {why}",
                a.image,
                known(id),
                known(session)
            ))
        });
        Ok(StopReport {
            processes: processes.collect(),
            still_running: still_running.chain(untold).collect(),
            notes,
        })
    }
}

/// The stopper (`paddock_proc::installed::stop_all` in the program).
pub trait StopPort {
    /// Stops every program of `images` that runs from `dir`, in every session.
    fn stop_all(&mut self, dir: &str, images: &[String]) -> Result<StopReport, String>;
}

/// The list to stop: `images` plus [`SELF_IMAGE`], without duplicates (case-insensitive), in order.
pub fn image_list(images: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for image in images
        .iter()
        .map(String::as_str)
        .chain(std::iter::once(SELF_IMAGE))
    {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(image)) {
            out.push(image.to_string());
        }
    }
    out
}

/// Runs the stop and returns the exit.
pub fn run(
    port: &mut dyn StopPort,
    dir: &str,
    images: &[String],
    log: &mut dyn Sink,
) -> (Exit, Vec<String>) {
    let list = image_list(images);
    log.line(
        "stop-all",
        &format!(
            "stopping {} program name(s) from the install folder",
            list.len()
        ),
    );
    match port.stop_all(dir, &list) {
        Err(reason) => {
            log.line("stop-all", &format!("failed: {reason}"));
            (Exit::Failed, Vec::new())
        }
        Ok(report) => {
            for note in &report.notes {
                log.line("stop-all", note);
            }
            for rec in &report.processes {
                log.process(rec);
            }
            if report.still_running.is_empty() {
                log.line(
                    "stop-all",
                    "done: nothing listed runs from the install folder",
                );
                (Exit::Ok, Vec::new())
            } else {
                log.line(
                    "stop-all",
                    &format!("still running: {}", report.still_running.join("; ")),
                );
                (Exit::StillRunning, report.still_running)
            }
        }
    }
}

/// The message for exit 11. It is the only place for the reasons while there is no install folder, and so no log.
pub fn abort_message(app: &str, still_running: &[String]) -> String {
    format!(
        "{app} could not be closed for every signed-in user. Ask them to quit {app}, then run this installer again. Still running: {}.",
        still_running.join("; ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Lines(Vec<String>);
    impl Sink for Lines {
        fn line(&mut self, phase: &str, message: &str) {
            self.0.push(format!("{phase}: {message}"));
        }
    }
    struct Fake(Result<StopReport, String>, Vec<(String, Vec<String>)>);
    impl StopPort for Fake {
        fn stop_all(&mut self, dir: &str, images: &[String]) -> Result<StopReport, String> {
            self.1.push((dir.into(), images.to_vec()));
            self.0.clone()
        }
    }
    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[cfg(has_proc_installed)]
    #[test]
    fn a_stop_that_nobody_could_check_is_a_failure_with_both_reasons() {
        use paddock_proc::installed::{StopError, StopReport as Raw};
        let table = Some(StopError::Table(5));
        let manager = Some(StopError::RestartManager {
            call: "RmGetList",
            code: 29,
        });
        let both = Raw {
            table_error: table.clone(),
            restart_manager_error: manager.clone(),
            ..Raw::default()
        };
        let why = StopReport::of(&both).unwrap_err();
        assert!(
            why.contains("(error 5)") && why.contains("error 29"),
            "{why}"
        );
        // One answer is enough, and what failed is noted.
        for (one, note) in [
            (
                Raw {
                    table_error: table,
                    ..Raw::default()
                },
                "(error 5)",
            ),
            (
                Raw {
                    restart_manager_error: manager,
                    ..Raw::default()
                },
                "error 29",
            ),
        ] {
            let report = StopReport::of(&one).unwrap();
            assert!(report.still_running.is_empty());
            assert!(
                report.notes.len() == 1 && report.notes[0].contains(note),
                "{report:?}"
            );
        }
        let (exit, _) = run(
            &mut Fake(Err(why), Vec::new()),
            "D",
            &[],
            &mut Lines::default(),
        );
        assert_eq!(exit, Exit::Failed);
    }

    #[cfg(has_proc_installed)]
    #[test]
    fn what_was_done_to_each_program_is_in_the_record() {
        use paddock_proc::installed::{Action, Outcome, StopReport as Raw};
        let me = paddock_proc::ProcessId::of(std::process::id()).unwrap();
        let action = |id, outcome| Action {
            image: "app.exe".into(),
            id,
            session: Some(2),
            outcome,
            graceful: false,
        };
        let report = StopReport::of(&Raw {
            actions: vec![
                action(Some(me), Outcome::Ended),
                action(None, Outcome::Skipped("it is this one".into())),
                action(Some(me), Outcome::Failed("error 5".into())),
                action(None, Outcome::Failed("no path".into())),
            ],
            still_running: s(&["app.exe", "other.exe"]),
            ..Raw::default()
        })
        .unwrap();
        let said: Vec<_> = report
            .processes
            .iter()
            .map(|p| p.outcome.as_str())
            .collect();
        assert_eq!(
            said,
            [
                "ended",
                "skipped: it is this one",
                "failed: error 5",
                "failed: no path"
            ]
        );
        let first = &report.processes[0];
        assert_eq!((first.pid, first.session), (Some(me.pid()), Some(2)));
        assert_eq!(first.started_ms, Some(me.started().as_micros() / 1000));
        assert_eq!(
            report.still_running,
            [
                format!("app.exe (process {}, session 2): error 5", me.pid()),
                "app.exe (process not known, session 2): no path".into(),
                "other.exe".into(),
            ]
        );
    }

    #[test]
    fn image_list_adds_self_once() {
        assert_eq!(
            image_list(&s(&["dyno.exe", "Dyno-Agent.exe"])),
            s(&["dyno.exe", "Dyno-Agent.exe", "paddock-setup.exe"])
        );
        assert_eq!(
            image_list(&s(&["PADDOCK-SETUP.exe", "a.exe", "A.EXE"])),
            s(&["PADDOCK-SETUP.exe", "a.exe"])
        );
        assert_eq!(image_list(&[]), s(&["paddock-setup.exe"]));
    }

    #[test]
    fn nothing_running_is_exit_ok_and_the_port_gets_the_full_list() {
        let mut port = Fake(Ok(StopReport::default()), vec![]);
        let mut log = Lines::default();
        assert_eq!(
            run(
                &mut port,
                r"C:\Program Files\Dyno",
                &s(&["dyno.exe"]),
                &mut log
            ),
            (Exit::Ok, vec![])
        );
        assert_eq!(
            port.1,
            vec![(
                r"C:\Program Files\Dyno".to_string(),
                s(&["dyno.exe", "paddock-setup.exe"])
            )]
        );
        assert!(log.0.iter().any(|l| l.starts_with("stop-all: done")));
    }

    #[test]
    fn something_still_running_is_exit_11_and_named() {
        let rec = ProcessRecord {
            image: "dyno.exe".into(),
            pid: Some(9),
            started_ms: Some(1),
            session: Some(3),
            method: "by-handle".into(),
            outcome: "still running".into(),
        };
        let report = StopReport {
            processes: vec![rec],
            still_running: s(&["dyno.exe"]),
            notes: vec!["SeDebugPrivilege could not be enabled (error 1300)".into()],
        };
        let mut port = Fake(Ok(report), vec![]);
        let mut log = Lines::default();
        let (exit, names) = run(&mut port, "D", &s(&["dyno.exe"]), &mut log);
        assert_eq!(exit, Exit::StillRunning);
        assert_eq!(
            names,
            s(&["dyno.exe"]),
            "the names for the installer's message"
        );
        assert_eq!(exit.code(), 11);
        assert!(
            log.0
                .iter()
                .any(|l| l.contains("dyno.exe") && l.contains("still running"))
        );
        assert!(
            log.0
                .iter()
                .any(|l| l.contains("SeDebugPrivilege could not be enabled (error 1300)"))
        );
    }

    #[test]
    fn a_port_error_is_a_failure_with_its_reason_logged() {
        let mut port = Fake(Err("restart manager session failed".into()), vec![]);
        let mut log = Lines::default();
        assert_eq!(run(&mut port, "D", &[], &mut log), (Exit::Failed, vec![]));
        assert!(
            log.0
                .iter()
                .any(|l| l.contains("restart manager session failed"))
        );
    }

    #[test]
    fn the_abort_message_names_the_app_and_programs() {
        let m = abort_message("Dyno", &s(&["dyno.exe", "dyno-agent.exe"]));
        assert_eq!(
            m,
            "Dyno could not be closed for every signed-in user. Ask them to quit Dyno, then run this installer again. Still running: dyno.exe; dyno-agent.exe."
        );
    }
}

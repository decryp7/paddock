//! The lines of the troubleshooting log that a front writes beside the command, and what it says when one of them may not be there.
//!
//! A typed command starts without waiting for them. What is not written yet when the front has nothing else to do is waited for, all of it
//! together until one moment; what is still missing then, or was refused, is said.

#[cfg(any(not(unix), test))]
use crate::front::record::{Beside, Ended};
use crate::front::record::{Gap, answer, on_its_thread};
use std::sync::mpsc::Receiver;
use std::time::Instant;

/// Lines on their way into the log. [`Lines::settle`] asks what became of them.
#[derive(Default)]
#[must_use = "whether the lines are in the log is only known after `settle`"]
pub struct Lines(Vec<Line>);

struct Line {
    /// What it tells.
    about: String,
    written: Receiver<Result<Result<(), String>, String>>,
}

impl Lines {
    /// Has `write` put a line that tells `about` into the log, on a thread; it answers why the line is not there.
    pub fn add(
        &mut self,
        about: String,
        write: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) {
        self.0.push(Line {
            about,
            written: on_its_thread(write),
        });
    }

    /// Waits until `until` at most and `say`s which lines the log may lack, and why.
    pub fn settle(self, until: Instant, say: &dyn Fn(&str)) {
        for line in self.0 {
            if let Err(why) = answer(&line.written, until).and_then(|written| written) {
                say(&format!(
                    "front: the troubleshooting log may lack a line: {}. The reason: {why}",
                    line.about
                ));
            }
        }
    }
}

/// What the line about `gap` in the record of `tool` tells.
pub fn about(tool: &str, gap: &Gap) -> String {
    match gap {
        Gap::Missing(why) => format!(
            "this `{tool}` is not on record ({why}), and a view of the records then does not count it as missing"
        ),
        Gap::NoCode(why) => format!("this `{tool}` is on record without its exit code ({why})"),
    }
}

/// The end of a front that waited for its tool: until `until`, the record, a line about its gap and the other `lines` have their time, all
/// together. `gap` writes that line.
#[cfg(any(not(unix), test))]
pub fn after_the_tool(
    tool: &str,
    (record, end): (Beside, Ended),
    gap: impl FnOnce(&Gap) -> Result<(), String> + Send + 'static,
    mut lines: Lines,
    until: Instant,
    say: &dyn Fn(&str),
) {
    if let Err(why) = record.finish(end, until) {
        lines.add(about(tool, &why), move || gap(&why));
    }
    lines.settle(until, say);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Sender, channel};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// When a writer is done, against the moment until which the front waits. Events decide it, no time.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum When {
        AtOnce,
        /// The front waits already.
        JustBefore,
        /// The front has just given up.
        JustAfter,
        Never,
        Refused,
    }
    use When::*;

    const LATE: &str = "it was not written in time (a slow disk or a busy machine)";
    const NO: &str = "Access is denied";

    /// What lets a writer go on; dropped, it never does.
    type Gate = (Sender<()>, Receiver<()>);

    /// Does `kept`, as late as `when` says.
    fn write(when: When, go: &Receiver<()>, kept: impl FnOnce()) -> Result<(), String> {
        match when {
            AtOnce => {}
            Refused => return Err(NO.into()),
            JustBefore | JustAfter | Never => go.recv().map_err(|_| "the test is over")?,
        }
        kept();
        Ok(())
    }

    /// The end of a front: what stands in the log at last, and what was said. `line` is about a command that no rule judged, `record` is the
    /// command's record and `gap` the line about it.
    fn end(line: Option<When>, record: When, gap: When) -> (Vec<&'static str>, Vec<String>) {
        let gives_up = |when| matches!(when, JustAfter | Never);
        let limit = if line.is_some_and(gives_up) || gives_up(record) {
            Duration::ZERO
        } else {
            paddock_testkit::HANG_GUARD
        };
        let log = Arc::new(Mutex::new(Vec::new()));
        let keep = |what| {
            let log = Arc::clone(&log);
            move || log.lock().unwrap().push(what)
        };
        let (line_go, line_waits): Gate = channel();
        let (record_go, record_waits): Gate = channel();
        let mut lines = Lines::default();
        if let Some(when) = line {
            let kept = keep("no rule");
            let work = move || write(when, &line_waits, kept);
            lines.add("no rule judged it".into(), work);
        }
        let (kept, line_on, record_on) = (keep("record"), line_go.clone(), record_go.clone());
        let beside = Beside::start(move |ended| {
            // This comes when the tool has ended, and the front waits from then on.
            ended.recv().map_err(|_| "no end came")?;
            if line == Some(JustBefore) {
                line_on.send(()).unwrap();
            }
            if record == JustBefore {
                record_on.send(()).unwrap();
            }
            drop((line_on, record_on));
            write(record, &record_waits, kept).map_err(Gap::from)
        });
        let ended = Ended {
            how: Ok(0),
            took: Duration::ZERO,
        };
        let (kept, said) = (keep("gap"), Mutex::new(Vec::new()));
        after_the_tool(
            "cargo",
            (beside, ended),
            move |_| write(gap, &channel().1, kept),
            lines,
            Instant::now() + limit,
            &|line| said.lock().unwrap().push(line.to_string()),
        );
        for (when, go, what) in [
            (line, line_go, "no rule"),
            (Some(record), record_go, "record"),
        ] {
            if when == Some(JustAfter) {
                go.send(()).unwrap();
                paddock_testkit::wait::wait_until("the late write is done", || {
                    log.lock().unwrap().contains(&what)
                });
            }
        }
        let kept = log.lock().unwrap().clone();
        (kept, said.into_inner().unwrap())
    }

    /// A judged command has no line, and so nothing is said.
    #[test]
    fn a_judged_command_is_on_record_and_nothing_is_said() {
        for record in [AtOnce, JustBefore] {
            assert_eq!(end(None, record, AtOnce), (vec!["record"], vec![]));
        }
    }

    #[test]
    fn a_line_about_an_unjudged_command_is_in_the_log_or_said() {
        let lost = |why| {
            vec![format!(
                "front: the troubleshooting log may lack a line: no rule judged it. The reason: {why}"
            )]
        };
        for (when, in_the_log, says) in [
            (AtOnce, true, vec![]),
            (JustBefore, true, vec![]),
            (JustAfter, true, lost(LATE)),
            (Never, false, lost(LATE)),
            (Refused, false, lost(NO)),
        ] {
            let (kept, mut said) = end(Some(when), AtOnce, AtOnce);
            // With no time left the record can be late too. Its rows are in the next test.
            said.retain(|line| !line.contains("not on record"));
            assert_eq!(kept.contains(&"no rule"), in_the_log, "{when:?}");
            assert_eq!(said, says, "{when:?}");
        }
    }

    /// A record that is missing is counted by a view, because a line about it is in the log. When that line is lost too, it is said.
    #[test]
    fn a_record_that_is_lost_is_in_the_log_or_said() {
        let lost = |record, gap| {
            vec![format!(
                "front: the troubleshooting log may lack a line: this `cargo` is not on record ({record}), and a view of the records then does not count it as missing. The reason: {gap}"
            )]
        };
        for (record, gap, in_the_log, says) in [
            (AtOnce, AtOnce, vec!["record"], vec![]),
            (JustBefore, AtOnce, vec!["record"], vec![]),
            (JustAfter, Refused, vec!["record"], lost(LATE, NO)),
            (Never, Refused, vec![], lost(LATE, NO)),
            (Refused, AtOnce, vec!["gap"], vec![]),
            (Refused, Refused, vec![], lost(NO, NO)),
        ] {
            let (kept, said) = end(None, record, gap);
            assert_eq!(kept, in_the_log, "{record:?}, {gap:?}");
            // With no time left, the line about the gap can be asked for before it has its answer.
            let (late, no) = (format!("reason: {LATE}"), format!("reason: {NO}"));
            let said: Vec<_> = said.iter().map(|l| l.replace(&late, &no)).collect();
            assert_eq!(said, says, "{record:?}, {gap:?}");
        }
    }

    /// A writer that fails is no slow disk.
    #[test]
    fn a_writer_that_stops_half_way_is_said_as_that() {
        let mut lines = Lines::default();
        lines.add("x".into(), || panic!("the test's own panic"));
        let said = Mutex::new(String::new());
        let until = Instant::now() + paddock_testkit::HANG_GUARD;
        lines.settle(until, &|line| said.lock().unwrap().push_str(line));
        let said = said.into_inner().unwrap();
        assert!(
            said.ends_with("The reason: the part that writes it failed"),
            "{said}"
        );
    }
}

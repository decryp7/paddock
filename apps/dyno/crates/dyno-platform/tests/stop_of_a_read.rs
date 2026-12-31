//! What a stop of Dyno does with a program that is read line by line, as macOS's `log` is. A binary of its own, because the stop holds for
//! the whole process.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use dyno_core::issues::ReadControl;
use dyno_platform::runner::{SystemRunner, ToolRunner};
use dyno_platform::running_tools::MayRunTools;
use std::time::Duration;

struct Never;

impl ReadControl for Never {
    fn cancelled(&self) -> bool {
        false
    }
    fn parsed(&self, _: u64) {}
    fn on_cancel(&self, _: Box<dyn Fn() + Send + Sync>) -> Box<dyn Send> {
        Box::new(())
    }
}

#[test]
fn a_program_that_is_read_line_by_line_ends_with_the_stop() {
    let agent = MayRunTools::begin();
    // The test's own stand-in: it prints a line and then runs for 10 minutes.
    let (program, args) = if cfg!(windows) {
        ("ping", vec!["-n".to_string(), "601".into(), "127.0.0.1".into()])
    } else {
        ("/bin/sh", vec!["-c".to_string(), "echo begun; sleep 600; true".into()])
    };
    let (began, begins) = std::sync::mpsc::channel();
    // clock: data — longer than the stand-in runs
    const LONG: Duration = Duration::from_secs(3600);
    let read = std::thread::spawn(move || SystemRunner.run_lines(program, &args, LONG, &Never, &mut |_| began.send(()).unwrap()));
    begins.recv_timeout(paddock_testkit::HANG_GUARD).expect("it prints");
    // By itself it would end long after this wait.
    assert!(agent.end(paddock_testkit::HANG_GUARD).is_empty(), "it ends with the stop");
    let why = read.join().unwrap().unwrap_err().to_string();
    assert!(why.contains("Dyno is stopping"), "a part is not taken for the whole answer: {why}");
}

#[cfg(test)]
mod red_proofs {
    const FAULTS: &[(&str, &str, &str)] = &[(
        "lines-kind",
        "a_program_that_is_read_line_by_line_ends_with_the_stop",
        "it ends with the stop",
    )];

    #[test]
    fn each_fault_is_seen_by_its_own_test() {
        dyno_core::red::proves(FAULTS);
    }
}

//! The questions of the trial. Each test is a process of its own, with endpoints of its own under a random name.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test may stop at the first surprise"
)]

mod calls;
mod cancel;
mod ends;
mod handover;
mod helper;
mod let_go;
mod locked;
mod pairs;
mod rights;
mod slow;
mod speed;

use paddock_ipc::endpoint::{Stream, pair};
use paddock_ipc::{Caller, Token};
use paddock_rpc::first::{Way, hear, say};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{ChildStdin, ChildStdout, Stdio};
use tokio::runtime::{Builder, Runtime};

#[global_allocator]
static MEMORY: paddock_rpc::counted::Counted = paddock_rpc::counted::Counted;

/// The trial's other program. It ends with the test, or when its standard input closes.
struct Child {
    program: paddock_proc::Supervised,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    _home: tempfile::TempDir,
}

impl Child {
    fn start(args: &[&str]) -> Child {
        let home = tempfile::tempdir().unwrap();
        let program = env!("CARGO_BIN_EXE_paddock-rpc-trial-child");
        let mut cmd = paddock_testkit::TestCommand::new_in(program, home.path())
            .into_parts()
            .0;
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let mut program = paddock_proc::Supervised::spawn(cmd).unwrap();
        Child {
            input: program.take_stdin(),
            output: BufReader::new(program.take_stdout().unwrap()),
            program,
            _home: home,
        }
    }

    /// Tells it where to connect, and the token.
    fn tell(&mut self, line: &str) {
        writeln!(self.input.as_mut().unwrap(), "{line}").unwrap();
    }

    fn line(&mut self) -> String {
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        line.trim_end().into()
    }

    /// What it still prints until its end, and its exit code: `None` for one that was ended by force (`kill` has waited for it).
    fn rest(mut self) -> (String, Option<i32>) {
        let mut rest = String::new();
        self.output.read_to_string(&mut rest).unwrap();
        (rest, self.program.wait().and_then(|end| end.code()))
    }
}

/// A runtime of its own for one end, as two programs have two.
fn runtime() -> Runtime {
    Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

/// Both ends of a connection after the first message: the accepted one with its caller, and the opened one.
fn greeted(way: Way) -> ((Stream, Caller), Stream) {
    let (mut accepted, mut opened) = pair().unwrap();
    let token = Token::random().unwrap();
    let caller = std::thread::scope(|s| {
        let child = s.spawn(|| say(&mut opened, &token, way).unwrap());
        let (heard, caller) = hear(&mut accepted, &token).unwrap();
        child.join().unwrap();
        assert_eq!(heard, way);
        caller
    });
    ((accepted, caller), opened)
}

//! `dev ci s3-guard`: the command line around `paddock_net::stall_guard`, the localhost proxy in front of CI's S3 compile cache that
//! cuts a request the store does not answer (user decision 2026-11-20; docs/research/2026-11-19-sccache.md section 8). The guard
//! itself, its rules and its tests are the shared crate's (ER-22); this file only starts it, tells the starter its port and writes
//! its log to a file.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use clap::{Args, Subcommand};
use paddock_ci_config::settings::PADDOCK_S3_GUARD_PORT;
use paddock_cli::note;
use paddock_net::stall_guard::{Guard, Limits, Log};
use std::io::Write;
use std::sync::Arc;

/// `dev ci s3-guard`.
#[derive(Subcommand)]
pub enum GuardCommand {
    /// Run the guard: listens on a free port of 127.0.0.1, prints `PORT <n>` on standard output once, then forwards until stopped.
    /// Started detached by `ci setup-rust`. Not for people.
    #[command(hide = true)]
    Serve(ServeArgs),
    /// Stop the guard that listens on this port (sent by `ci sccache-stats`); does nothing when none answers.
    Stop(StopArgs),
}

/// `serve`'s arguments.
#[derive(Args)]
pub struct ServeArgs {
    /// `host:port` of the store.
    #[arg(long)]
    upstream: String,
    /// A file the guard appends one line to for every refusal, stall and trip (never a key); `sccache-stats` prints it.
    #[arg(long)]
    log: std::path::PathBuf,
}

/// `stop`'s arguments.
#[derive(Args)]
pub struct StopArgs {
    /// The guard's port on 127.0.0.1.
    #[arg(long)]
    port: u16,
}

/// Writes the guard's lines to `path`, whose folder is there. Not through `log_text::keep`: that makes the folder, and the folder of a job
/// that is over would come back for good.
fn log_to(path: std::path::PathBuf) -> Log {
    Arc::new(move |line: &str| {
        // Each connection has its thread: a line goes in whole.
        crate::log_text::or_warn(
            paddock_env::append_line(&path, format_args!("s3-guard: {line}")),
            "s3-guard: a line of its log is not kept",
        );
    })
}

/// `ci s3-guard serve`: binds a free port, tells the starter on standard output, forwards until stopped. Returns the exit code.
pub fn run_serve(a: &ServeArgs, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let guard = match Guard::bind(a.upstream.clone(), Limits::default()) {
        Ok(g) => g,
        Err(e) => {
            note(
                err,
                &format!("::error::s3-guard: {e}. Next: the job's sccache runs on its local disk alone."),
            );
            return 1;
        }
    };
    // The starter reads this one line and lets go of the pipe; the guard writes nothing more to it. A guard whose port nobody was told would
    // run on for nobody.
    if let Err(e) = writeln!(out, "PORT {}", guard.port()).and_then(|()| out.flush()) {
        note(
            err,
            &format!("::error::s3-guard: its starter was not told the port: {e}. Next: the job's sccache runs on its local disk alone."),
        );
        return 1;
    }
    guard.serve(log_to(a.log.clone()));
    0
}

/// Sends the stop request to the guard on `port`. Never fails; a missing guard is not an error, and one that did not hear it ends by itself.
pub fn stop(port: u16) {
    let _ = paddock_net::stall_guard::stop(port);
}

/// Ends what the S3 level left running for this job: the timeout guard (its port is `PADDOCK_S3_GUARD_PORT`, set by `ci setup-rust`
/// only when the S3 level is on) and the job's own sccache server, whose environment holds the S3 secret until it ends (review of
/// 534918839, P2: a server that outlives its job is readable by a later job of the same user on a host runner). Called by
/// `ci sccache-stats` and, as the net under it, by `ci isolation release`, the last step of every host job (`if: always()`), so a job
/// whose stats step never ran still stops it. Does nothing, and runs nothing, when the S3 level was not on for this job; never fails.
pub fn stop_job_cache(env: &std::collections::HashMap<String, String>, out: &mut dyn Write) {
    let Some(port) = env.get(PADDOCK_S3_GUARD_PORT.name).and_then(|p| p.parse::<u16>().ok()) else {
        return;
    };
    stop(port);
    let mut log = Vec::new();
    let asked = crate::ci_tool::ToolCall::new("sccache")
        .args(["--stop-server"])
        .pass(["SCCACHE_*"])
        .run(env, &mut log);
    note(out, String::from_utf8_lossy(&log).trim_end());
    let stop = crate::sccache_answer::stopped(asked);
    if let Some(said) = stop.said {
        note(out, &said);
    }
    if let Some(why) = stop.not_known {
        note(
            out,
            &format!(
                "::warning::s3-guard: whether the job's sccache server was stopped is not known: {why}. It ends by itself after {} minutes without work, and until then it holds the job's S3 key. Next, when that is too long: look on the runner for `sccache` and end the one of this job by hand",
                crate::slots::DEFAULT_MAX_HOLD_SECS / 60
            ),
        );
    }
}

/// The command over the real process.
pub fn run(cmd: &GuardCommand, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    match cmd {
        GuardCommand::Serve(a) => run_serve(a, out, err),
        GuardCommand::Stop(a) => {
            stop(a.port);
            0
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use paddock_testkit::{Actions, StandIn};
    use std::collections::HashMap;
    use std::io::Read;

    /// The starter reads the port from one line. When that line cannot be written nobody knows the guard, so it does not go on serving.
    #[test]
    fn a_guard_whose_port_nobody_was_told_ends_at_once() {
        struct Closed;
        impl Write for Closed {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let d = tempfile::tempdir().unwrap();
        let args = ServeArgs {
            upstream: "127.0.0.1:9".into(),
            log: d.path().join("guard.log"),
        };
        let mut err = Vec::new();
        assert_eq!(run_serve(&args, &mut Closed, &mut err), 1);
        let said = String::from_utf8(err).unwrap();
        assert!(said.contains("was not told the port") && said.contains("local disk"), "{said}");
    }

    /// Without a `sccache` to ask, the job's server may go on with the job's key: that is said, and the guard is stopped all the same.
    #[test]
    fn a_job_end_that_cannot_ask_the_server_to_stop_says_so() {
        let d = crate::ci_host::canonical_tempdir();
        let guard = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = guard.local_addr().unwrap().port().to_string();
        let env = HashMap::from([
            ("PATH".to_string(), d.path().display().to_string()),
            ("PADDOCK_S3_GUARD_PORT".to_string(), port),
        ]);
        let mut out = Vec::new();
        stop_job_cache(&env, &mut out);
        let said = String::from_utf8(out).unwrap();
        assert!(said.contains("could not be run") && said.contains("S3 key"), "{said}");
    }

    /// A stop that ran and failed was silent. Its words stand there now; without a server they are the normal answer, so they are no warning.
    #[test]
    fn a_stop_that_failed_is_said_in_its_own_words() {
        let d = crate::ci_host::canonical_tempdir();
        StandIn::new(d.path(), "sccache")
            .stderr("sccache: error: nobody answers")
            .exit(2)
            .install()
            .unwrap();
        let guard = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let env = HashMap::from([
            ("PATH".to_string(), d.path().display().to_string()),
            ("PADDOCK_S3_GUARD_PORT".to_string(), guard.local_addr().unwrap().port().to_string()),
        ]);
        let mut out = Vec::new();
        stop_job_cache(&env, &mut out);
        let said = String::from_utf8(out).unwrap();
        assert!(said.contains("nobody answers") && !said.contains("::warning::"), "{said}");
    }

    /// The guard outlives its job: its line does not make the job's folder again.
    #[test]
    fn a_line_of_the_guard_does_not_bring_the_jobs_folder_back() {
        let d = tempfile::tempdir().unwrap();
        let folder = d.path().join("gone");
        let log = log_to(folder.join("guard.log"));
        log("no connection for a long time: the guard ends");
        assert!(!folder.try_exists().unwrap());
        std::fs::create_dir(&folder).unwrap();
        log("one more");
        assert_eq!(std::fs::read_to_string(folder.join("guard.log")).unwrap(), "s3-guard: one more\n");
    }

    /// `stop_job_cache` ends the guard and the sccache server of an S3 job, and runs nothing for a job without the S3 level.
    #[test]
    fn the_job_end_stops_the_guard_and_the_server_only_for_an_s3_job() {
        let d = crate::ci_host::canonical_tempdir();
        let calls = d.path().join("calls").display().to_string();
        StandIn::new(d.path(), "sccache")
            .answers(Actions::new().appends_with(&calls, "sccache {args} port={env:SCCACHE_SERVER_PORT|}\n"))
            .install()
            .unwrap();
        let guard = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = guard.local_addr().unwrap().port().to_string();
        let env: HashMap<String, String> = [
            ("PATH".to_string(), format!("{}:/usr/bin:/bin", d.path().display())),
            ("SCCACHE_SERVER_PORT".to_string(), "4501".to_string()),
            ("PADDOCK_S3_GUARD_PORT".to_string(), port),
        ]
        .into();
        let mut out = Vec::new();
        stop_job_cache(&env, &mut out);
        assert_eq!(
            std::fs::read_to_string(d.path().join("calls")).unwrap(),
            "sccache --stop-server port=4501\n"
        );
        let (mut c, _) = guard.accept().unwrap();
        let mut got = Vec::new();
        c.read_to_end(&mut got).unwrap();
        assert_eq!(got, paddock_net::stall_guard::STOP_MAGIC, "the guard got the stop request");
        // A job without the S3 level: nothing runs (a local-disk server of another job is never stopped from here).
        std::fs::remove_file(d.path().join("calls")).unwrap();
        let plain: HashMap<String, String> = env
            .iter()
            .filter(|(k, _)| *k != "PADDOCK_S3_GUARD_PORT")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        stop_job_cache(&plain, &mut out);
        assert!(
            !d.path().join("calls").try_exists().unwrap(),
            "no sccache call without the S3 level"
        );
    }
}

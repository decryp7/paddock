//! The one download: `curl` run once per try, with our own bounded retry (ER-22; docs/lessons.md, "A tool's exit code changed with
//! the OS").
//!
//! Why not `curl --retry`: the `/usr/bin/curl` 8.14.1 of macOS 27.3 exits 0 after a FAILED transfer when `--retry N` (N > 0) is
//! given and the error is not one it retries (HTTP 404, a refused port, a missing `file://`). A download that read that as a success
//! went on to a checksum of a file that was not there. So this module never passes `--retry` (`tests/it/download_lint.rs` refuses it in tracked source), and it does not trust the exit code alone: a try succeeds only when
//! curl exits 0 AND the output file exists.
//!
//! The retry is ours: pauses of 1, 2, 4 s and so on through the [`Clock`] (a test's clock never sleeps), together five minutes
//! (`paddock_proc::STALL`), and only for what curl itself calls transient: a timeout, a connection error, an HTTP 408, 429 or 5xx. A failed try
//! leaves no partial file. Every try is logged: its number, the exit code, the HTTP status and the next step.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::ci_tool::{ToolCall, tail};
use crate::log_text::{or_warn, write_line};
use crate::wait::Clock;
use paddock_env::{There, there};
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

/// The pause before the second try; each one after it is twice as long.
const FIRST_PAUSE: Duration = Duration::from_secs(1);

/// Why a download did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failed {
    /// curl was not started (the message names what to do).
    Start(String),
    /// The last try failed: how it ended, what it said, and how many tries were made.
    Tries {
        /// `exit 22`, `exit 0 but no file`.
        how: String,
        /// The tail of curl's error output.
        stderr: String,
        /// Tries made.
        tries: u32,
        /// The HTTP status of the last one, 0 when there was none.
        status: u32,
    },
}

/// The exit code curl ended with, from `Ran::how` (`exit 22`); `None` for a signal or a timeout.
fn exit_code(how: &str) -> Option<i32> {
    how.strip_prefix("exit ")?.split_whitespace().next()?.parse().ok()
}

/// The HTTP status `-w %{http_code}` wrote (0 when curl got none).
fn status_of(stdout: &str) -> u32 {
    let t = stdout.trim();
    t.get(t.len().saturating_sub(3)..).and_then(|end| end.parse().ok()).unwrap_or(0)
}

/// Whether a failed try is worth another: what curl calls transient (timeout, connection error) or an HTTP 408, 429 or 5xx.
/// An exit 0 without a file, a 404, a bad URL, a full disk are not, and neither is a curl that we ended.
pub fn transient(how: &str, status: u32) -> bool {
    match exit_code(how) {
        // Not an exit code: a signal, or we ended it.
        None => false,
        // 5 proxy, 6 host, 7 connect, 18 partial file, 28 timeout, 35 TLS connect, 52 empty reply, 55 send, 56 receive.
        Some(5 | 6 | 7 | 18 | 28 | 35 | 52 | 55 | 56) => true,
        Some(22) => matches!(status, 408 | 429 | 500..=599),
        Some(_) => false,
    }
}

/// Takes what an earlier try left. A missing file is the normal case.
fn forget(dest: &Path) -> Result<(), String> {
    match there(std::fs::remove_file(dest)) {
        There::Yes(()) | There::No => Ok(()),
        There::NotKnown(e) => Err(format!("{} from an earlier try can't be removed: {e}", dest.display())),
    }
}

/// A line of the log. It decides nothing, so one that can't be written is only a warning.
fn note(log: &mut dyn Write, line: &str) {
    or_warn(write_line(log, line), "a line of the download's log is lost");
}

/// Makes curl give up a server that sends not one byte for `paddock_proc::STALL`: the one limit of every call to a server that may be slow.
pub const SILENT_SERVER: [&str; 4] = ["--speed-limit", "1", "--speed-time", "300"];

/// How long curl waits for a connection, when the caller's call sets no limit of its own.
// clock: matter — the server's system takes a connection, however busy the server is; a try without one ends, and whoever repeats goes on
pub const CONNECTS_WITHIN: [&str; 2] = ["--connect-timeout", "20"];

/// Downloads `url` into `dest` with `base` (a `curl` call that carries every option but `-o`, `-w` and the URL: `-fsSL`, limits,
/// the environment to pass, the secrets to mask). `Ok` means curl exited 0 and `dest` exists. Each try is logged to `log`.
///
/// However slow it is, a download goes on while bytes come: curl gives up a server that sends none for five minutes (`paddock_proc::STALL`).
/// A try that ended after that long is not followed by another: the server had its time.
pub fn fetch(
    env: &HashMap<String, String>,
    base: &ToolCall,
    url: &str,
    dest: &Path,
    clock: &mut dyn Clock,
    log: &mut dyn Write,
) -> Result<(), Failed> {
    let shown = base.masked(url);
    let mut n = 0;
    let mut pauses = paddock_env::patience::pauses(FIRST_PAUSE);
    loop {
        // It would pass for the new file, where curl ends well and writes none.
        forget(dest).map_err(|stays| Failed::Start(format!("nothing was downloaded: {stays}. Remove it, then start again.")))?;
        n += 1;
        // The rest after the URL, so the positions of these do not move (curl takes options anywhere).
        let mut call = base
            .clone()
            .args(["-w", "%{http_code}", "-o", &dest.to_string_lossy(), url])
            .args(SILENT_SERVER);
        if !base.has_arg("--connect-timeout") {
            call = call.args(CONNECTS_WITHIN);
        }
        let begun = clock.elapsed();
        let ran = call.run(env, log).map_err(Failed::Start)?;
        let status = ran.stdout.as_deref().map_or(0, status_of);
        // A file that cannot be looked at is no download anybody can use: the try counts as failed and says so.
        let present = matches!(there(dest.metadata()), There::Yes(m) if m.is_file());
        if ran.success && present {
            note(log, &format!("download: try {n} of {shown}: {} and HTTP {status}; done.", ran.how));
            return Ok(());
        }
        if let Err(stays) = forget(dest) {
            note(log, &format!("download: {stays}"));
        }
        let how = if ran.success {
            "exit 0 but no file was written".to_string()
        } else {
            ran.how.clone()
        };
        let stderr = tail(&ran.stderr, 3).trim().to_string();
        let had_its_time = clock.elapsed().saturating_sub(begun) >= paddock_proc::STALL;
        let (next, pause) = if !transient(&how, status) {
            (
                "not retried (not a transient error); check the URL, the tag and the access".to_string(),
                None,
            )
        } else if had_its_time {
            let said = "not tried again, because this try took five minutes or more; check the network path to the server and run it again";
            (said.to_string(), None)
        } else if let Some(pause) = pauses.next() {
            (format!("transient; waiting {} s, then try {}", pause.as_secs(), n + 1), Some(pause))
        } else {
            let said = "given up after five minutes of pauses; check the network path to the server and run it again";
            (said.to_string(), None)
        };
        note(log, &format!("download: try {n} of {shown}: {how}, HTTP {status}; {next}."));
        let Some(pause) = pause else {
            return Err(Failed::Tries {
                how,
                stderr,
                tries: n,
                status,
            });
        };
        clock.sleep(pause);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transient_is_what_curl_calls_transient_and_nothing_else() {
        for ok in [
            ("exit 28", 0),
            ("exit 7", 0),
            ("exit 6", 0),
            ("exit 56", 0),
            ("exit 22", 503),
            ("exit 22", 429),
            ("exit 22", 408),
        ] {
            assert!(transient(ok.0, ok.1), "{ok:?}");
        }
        for bad in [
            ("exit 22", 404),
            ("exit 22", 403),
            ("exit 22", 0),
            ("exit 37", 0),
            ("exit 23", 0),
            ("signal 9", 0),
            ("ended, because it did not get on", 0),
            ("exit 0", 200),
        ] {
            assert!(!transient(bad.0, bad.1), "{bad:?}");
        }
    }

    #[test]
    fn the_status_is_the_last_three_digits() {
        assert_eq!(
            (status_of("404"), status_of(""), status_of("x"), status_of("40\u{fffd}")),
            (404, 0, 0, 0)
        );
    }

    #[cfg(unix)]
    mod fake {
        use super::*;

        #[derive(Default)]
        struct Sleeps(Vec<Duration>);
        impl Clock for Sleeps {
            fn elapsed(&self) -> Duration {
                self.0.iter().sum()
            }
            fn sleep(&mut self, d: Duration) {
                self.0.push(d);
            }
        }

        /// A `curl` that follows `script` (a `sh` body): `$OUT` is the `-o` file, `$TRY` the number of this call.
        fn curl(dir: &Path, script: &str) -> ToolCall {
            let path = dir.join("fake-curl");
            let body = format!(
                "#!/bin/sh\nALL=\"$*\"; OUT=; while [ $# -gt 0 ]; do [ \"$1\" = -o ] && OUT=$2; shift; done\n\
                 C=\"{d}/count\"; TRY=$(( $(cat \"$C\" 2>/dev/null || echo 0) + 1 )); echo $TRY > \"$C\"\n{script}\n",
                d = dir.display()
            );
            paddock_testkit::exe::write_program(&path, body).unwrap();
            ToolCall::new(path.to_string_lossy().into_owned())
        }

        /// A file of an earlier try that stays would pass for the new one, so nothing is fetched. Here a folder stands in its place.
        #[test]
        fn what_an_earlier_try_left_and_cannot_be_removed_ends_it() {
            let d = tempfile::tempdir().unwrap();
            let base = curl(d.path(), "exit 0");
            let dest = d.path().join("got");
            std::fs::create_dir(&dest).unwrap();
            let r = fetch(
                &HashMap::new(),
                &base,
                "https://h/x",
                &dest,
                &mut Sleeps::default(),
                &mut Vec::new(),
            );
            let Err(Failed::Start(why)) = r else { panic!("{r:?}") };
            assert!(why.contains("can't be removed"), "{why}");
            assert!(!d.path().join("count").try_exists().unwrap(), "curl was started");
        }

        fn run(script: &str) -> (Result<(), Failed>, Vec<Duration>, String, bool) {
            let d = tempfile::tempdir().unwrap();
            let base = curl(d.path(), script);
            let dest = d.path().join("got");
            let mut clock = Sleeps::default();
            let mut log = Vec::new();
            let r = fetch(&HashMap::new(), &base, "https://u:pw@h/x", &dest, &mut clock, &mut log);
            (r, clock.0, String::from_utf8(log).unwrap(), dest.try_exists().unwrap())
        }

        #[test]
        fn a_curl_that_prints_an_error_writes_no_file_and_exits_0_is_a_failure() {
            // The macOS 27.3 behaviour of `curl --retry`: the transfer failed, the exit code says 0.
            let (r, sleeps, log, exists) = run("echo 'curl: (22) The requested URL returned error: 404' >&2\nexit 0");
            match r {
                Err(Failed::Tries { how, tries, .. }) => assert_eq!((how.as_str(), tries), ("exit 0 but no file was written", 1)),
                other => panic!("{other:?}"),
            }
            assert!(sleeps.is_empty() && !exists, "no retry of a permanent failure, no file");
            assert!(log.contains("not retried"), "{log}");
        }

        #[test]
        fn a_transient_failure_is_retried_with_the_clock_and_a_partial_file_is_removed() {
            let (r, sleeps, log, exists) =
                run("if [ $TRY -lt 3 ]; then echo part > \"$OUT\"; printf 503; exit 22; fi\necho data > \"$OUT\"; printf 200; exit 0");
            assert_eq!(r, Ok(()));
            assert_eq!(sleeps, [Duration::from_secs(1), Duration::from_secs(2)]);
            assert!(exists);
            assert!(
                log.contains("try 1 of") && log.contains("HTTP 503") && log.contains("waiting 1 s, then try 2"),
                "{log}"
            );
        }

        #[test]
        fn the_tries_are_bounded_and_a_404_is_not_retried() {
            let (r, sleeps, _, exists) = run("printf 503; exit 22");
            assert!(matches!(r, Err(Failed::Tries { tries: 10, .. })), "{r:?}");
            assert_eq!((sleeps.len(), sleeps.iter().sum()), (9, paddock_proc::STALL));
            assert!(!exists);
            let (r, sleeps, _, _) = run("printf 404; exit 22");
            assert!(matches!(r, Err(Failed::Tries { tries: 1, status: 404, .. })), "{r:?}");
            assert!(sleeps.is_empty());
        }

        #[test]
        fn every_try_writing_a_part_and_failing_leaves_no_file() {
            let (r, _, _, exists) = run("echo part > \"$OUT\"; printf 503; exit 22");
            assert!(matches!(r, Err(Failed::Tries { tries: 10, .. })), "{r:?}");
            assert!(!exists, "a failed try leaves no partial file");
        }

        #[test]
        fn a_part_from_an_earlier_try_is_not_taken_for_the_file_of_a_later_exit_0_that_wrote_nothing() {
            let (r, _, _, exists) = run("if [ $TRY -lt 2 ]; then echo part > \"$OUT\"; printf 503; exit 22; fi\nexit 0");
            match r {
                Err(Failed::Tries { how, tries, .. }) => assert_eq!((how.as_str(), tries), ("exit 0 but no file was written", 2)),
                other => panic!("{other:?}"),
            }
            assert!(!exists);
        }

        /// A clock on which every try takes `.0`.
        struct Ticking(Duration, std::cell::Cell<Duration>);
        impl Clock for Ticking {
            fn elapsed(&self) -> Duration {
                self.1.replace(self.1.get() + self.0)
            }
            fn sleep(&mut self, _: Duration) {}
        }

        #[test]
        fn a_slow_try_is_followed_by_another_and_one_of_five_minutes_is_not() {
            for (took, want) in [(299, 10), (300, 1)] {
                let d = tempfile::tempdir().unwrap();
                let base = curl(d.path(), "exit 28");
                let mut clock = Ticking(Duration::from_secs(took), Default::default());
                let mut log = Vec::new();
                let r = fetch(&HashMap::new(), &base, "https://h/x", &d.path().join("g"), &mut clock, &mut log);
                assert!(matches!(r, Err(Failed::Tries { tries, .. }) if tries == want), "{took} s: {r:?}");
            }
        }

        #[test]
        fn curl_gives_up_a_server_that_is_silent_as_long_as_any_program_may_be() {
            assert_eq!(SILENT_SERVER[3], paddock_proc::STALL.as_secs().to_string());
            let d = tempfile::tempdir().unwrap();
            let base = curl(d.path(), "echo \"$ALL\" > \"$OUT.args\"; printf 404; exit 22");
            let dest = d.path().join("g");
            let r = fetch(
                &HashMap::new(),
                &base,
                "https://h/x",
                &dest,
                &mut Sleeps::default(),
                &mut Vec::new(),
            );
            assert!(r.is_err());
            let args = std::fs::read_to_string(d.path().join("g.args")).unwrap();
            assert!(args.contains(&SILENT_SERVER.join(" ")), "{args}");
        }

        #[test]
        fn curl_gets_a_connect_timeout_unless_the_caller_set_one() {
            let seen = |base_args: &[&str]| {
                let d = tempfile::tempdir().unwrap();
                let base = curl(d.path(), "echo \"$ALL\" > \"$OUT.args\"; printf 404; exit 22").args(base_args.iter().copied());
                let dest = d.path().join("g");
                let _ = fetch(
                    &HashMap::new(),
                    &base,
                    "https://h/x",
                    &dest,
                    &mut Sleeps::default(),
                    &mut Vec::new(),
                );
                std::fs::read_to_string(d.path().join("g.args")).unwrap()
            };
            assert!(seen(&[]).contains("--connect-timeout 20"));
            let own = seen(&["--connect-timeout", "10"]);
            assert!(
                own.contains("--connect-timeout 10") && !own.contains("--connect-timeout 20"),
                "{own}"
            );
        }

        #[test]
        fn the_log_never_shows_a_secret() {
            // A long secret no random temp-folder name in a logged path can contain ("pw" did, once).
            const CANARY: &str = "canary-canary-canary-canary";
            let logged = |masked: bool| {
                let d = tempfile::tempdir().unwrap();
                let mut base = curl(d.path(), "printf 404; exit 22");
                if masked {
                    base = base.secret(CANARY);
                }
                let mut log = Vec::new();
                let url = format!("https://u:{CANARY}@h/x");
                let _ = fetch(&HashMap::new(), &base, &url, &d.path().join("g"), &mut Sleeps::default(), &mut log);
                String::from_utf8(log).unwrap()
            };
            assert!(!logged(true).contains(CANARY));
            // The control: with the mask removed the same run does print it, so the assertion above can see a leak.
            assert!(logged(false).contains(CANARY), "the control run must show the secret");
        }
    }
}

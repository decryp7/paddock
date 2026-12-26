//! The one download: `curl` run once per try, with our own bounded retry (ER-22; docs/lessons.md, "A tool's exit code changed with
//! the OS").
//!
//! Why not `curl --retry`: the `/usr/bin/curl` 8.14.1 of macOS 27.3 exits 0 after a FAILED transfer when `--retry N` (N > 0) is
//! given and the error is not one it retries (HTTP 404, a refused port, a missing `file://`). A download that read that as a success
//! went on to a checksum of a file that was not there. So this module never passes `--retry` (`tests/it/download_lint.rs` refuses it in tracked source), and it does not trust the exit code alone: a try succeeds only when
//! curl exits 0 AND the output file exists.
//!
//! The retry is ours: at most [`MAX_TRIES`] tries, a wait of 1, 2, 4 s between them through the [`Clock`] (a test's clock never
//! sleeps), and only for what curl itself calls transient: a timeout, a connection error, an HTTP 408, 429 or 5xx. A failed try
//! leaves no partial file. Every try is logged: its number, the exit code, the HTTP status and the next step.

use crate::ci_tool::{ToolCall, tail};
use crate::wait::Clock;
use paddock_env::{There, there};
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

/// Tries in all (the first and up to three more), the same count `--retry 3` allowed.
pub const MAX_TRIES: u32 = 4;

/// The wait before the try after number `n` (1-based): 1 s, 2 s, 4 s.
pub fn wait_after(n: u32) -> Duration {
    Duration::from_secs(1u64 << (n - 1).min(6))
}

/// Why a download did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failed {
    /// curl could not be started (the message names what to do).
    Start(String),
    /// The last try failed: how it ended, what it said, and how many tries were made.
    Tries {
        /// `exit 22`, `timed out after 300 s`, `exit 0 but no file`.
        how: String,
        /// The tail of curl's error output.
        stderr: String,
        /// Tries made.
        tries: u32,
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
/// An exit 0 without a file, a 404, a bad URL, a full disk are not.
pub fn transient(how: &str, status: u32) -> bool {
    match exit_code(how) {
        // Not an exit code: a signal, or our timeout ending the try.
        None => how.starts_with("timed out"),
        // 5 proxy, 6 host, 7 connect, 18 partial file, 28 timeout, 35 TLS connect, 52 empty reply, 55 send, 56 receive.
        Some(5 | 6 | 7 | 18 | 28 | 35 | 52 | 55 | 56) => true,
        Some(22) => matches!(status, 408 | 429 | 500..=599),
        Some(_) => false,
    }
}

fn forget(dest: &Path) {
    // A file that cannot be removed is caught by the caller's checksum; a missing one is the normal case.
    let _ = std::fs::remove_file(dest);
}

/// Seconds curl waits to connect, when the caller's call sets no `--connect-timeout` of its own.
pub const CONNECT_TIMEOUT_SECS: &str = "20";

/// Downloads `url` into `dest` with `base` (a `curl` call that carries every option but `-o`, `-w` and the URL: `-fsSL`, limits,
/// the environment to pass, the secrets to mask). `Ok` means curl exited 0 and `dest` exists. Each try is logged to `log`.
///
/// `base`'s timeout is the TOTAL for all tries and the waits between them, measured on `clock` (it was the limit of the whole
/// `curl --retry` run before): a try gets what is left of it, and no new try starts when the wait would pass it.
pub fn fetch(
    env: &HashMap<String, String>,
    base: &ToolCall,
    url: &str,
    dest: &Path,
    clock: &mut dyn Clock,
    log: &mut dyn Write,
) -> Result<(), Failed> {
    let shown = base.masked(url);
    let total = base.limit();
    let begun = clock.elapsed();
    let spent = |clock: &dyn Clock| clock.elapsed().saturating_sub(begun);
    let mut n = 0;
    loop {
        n += 1;
        forget(dest);
        let mut call = base
            .clone()
            .timeout(total.saturating_sub(spent(clock)).max(Duration::from_secs(1)))
            .args(["-w", "%{http_code}", "-o", &dest.to_string_lossy(), url]);
        if !base.has_arg("--connect-timeout") {
            // After the URL, so the positions of the others do not move (curl takes options anywhere).
            call = call.args(["--connect-timeout", CONNECT_TIMEOUT_SECS]);
        }
        // Logged from the call itself, so the log shows the limit curl was really given.
        let limit = call.limit();
        let ran = call.run(env, log).map_err(Failed::Start)?;
        let status = ran.stdout.as_deref().map_or(0, status_of);
        // A file that cannot be looked at is no download anybody can use: the try counts as failed and says so.
        let present = matches!(there(dest.metadata()), There::Yes(m) if m.is_file());
        if ran.success && present {
            let _ = writeln!(
                log,
                "download: try {n}/{MAX_TRIES} of {shown} (limit {} s): {} and HTTP {status}; done.",
                limit.as_secs(),
                ran.how
            );
            return Ok(());
        }
        forget(dest);
        let how = if ran.success {
            "exit 0 but no file was written".to_string()
        } else {
            ran.how.clone()
        };
        let stderr = tail(&ran.stderr, 3).trim().to_string();
        let out_of_time = spent(clock) + wait_after(n) >= total;
        let again = n < MAX_TRIES && transient(&how, status) && !out_of_time;
        let next = if out_of_time && n < MAX_TRIES && transient(&how, status) {
            format!("transient, but the total limit of {} s is used up", total.as_secs())
        } else if again {
            format!("transient; waiting {} s, then try {}", wait_after(n).as_secs(), n + 1)
        } else if n >= MAX_TRIES && transient(&how, status) {
            "tries used up; check the network path to the server and run it again".to_string()
        } else {
            "not retried (not a transient error); check the URL, the tag and the access".to_string()
        };
        let _ = writeln!(
            log,
            "download: try {n}/{MAX_TRIES} of {shown} (limit {} s): {how}, HTTP {status}; {next}.",
            limit.as_secs()
        );
        if !again {
            let how = if out_of_time && transient(&how, status) && n < MAX_TRIES {
                format!("{how}; total limit of {} s used up", total.as_secs())
            } else {
                how
            };
            return Err(Failed::Tries { how, stderr, tries: n });
        }
        clock.sleep(wait_after(n));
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
        assert!(transient("timed out after 300 s", 0));
        for bad in [
            ("exit 22", 404),
            ("exit 22", 403),
            ("exit 22", 0),
            ("exit 37", 0),
            ("exit 23", 0),
            ("signal 9", 0),
            ("exit 0", 200),
        ] {
            assert!(!transient(bad.0, bad.1), "{bad:?}");
        }
    }

    #[test]
    fn the_wait_doubles_and_is_bounded() {
        assert_eq!((1..=3).map(|n| wait_after(n).as_secs()).collect::<Vec<_>>(), [1, 2, 4]);
        assert!(wait_after(100) <= Duration::from_secs(64));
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
        use std::os::unix::fs::PermissionsExt;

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
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            ToolCall::new(path.to_string_lossy().into_owned())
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
                log.contains("try 1/4") && log.contains("HTTP 503") && log.contains("waiting 1 s, then try 2"),
                "{log}"
            );
        }

        #[test]
        fn the_tries_are_bounded_and_a_404_is_not_retried() {
            let (r, sleeps, _, exists) = run("printf 503; exit 22");
            assert!(matches!(r, Err(Failed::Tries { tries: 4, .. })), "{r:?}");
            assert_eq!(sleeps.len(), 3);
            assert!(!exists);
            let (r, sleeps, _, _) = run("printf 404; exit 22");
            assert!(matches!(r, Err(Failed::Tries { tries: 1, .. })), "{r:?}");
            assert!(sleeps.is_empty());
        }

        #[test]
        fn every_try_writing_a_part_and_failing_leaves_no_file() {
            let (r, _, _, exists) = run("echo part > \"$OUT\"; printf 503; exit 22");
            assert!(matches!(r, Err(Failed::Tries { tries: 4, .. })), "{r:?}");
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

        /// A clock that goes on 100 s every time it is read, as a curl that takes that long would.
        struct Ticking(std::cell::Cell<u64>, Vec<Duration>);
        impl Clock for Ticking {
            fn elapsed(&self) -> Duration {
                self.0.set(self.0.get() + 100);
                Duration::from_secs(self.0.get())
            }
            fn sleep(&mut self, d: Duration) {
                self.1.push(d);
            }
        }

        #[test]
        fn the_total_limit_is_for_all_tries_together_on_the_injected_clock() {
            let d = tempfile::tempdir().unwrap();
            let base = curl(d.path(), "printf 503; exit 22").timeout(Duration::from_secs(250));
            let mut clock = Ticking(Default::default(), Vec::new());
            let r = fetch(
                &HashMap::new(),
                &base,
                "https://h/x",
                &d.path().join("g"),
                &mut clock,
                &mut Vec::new(),
            );
            match r {
                Err(Failed::Tries { how, tries, .. }) => {
                    assert!(tries < MAX_TRIES, "{tries} tries");
                    assert!(how.contains("total limit of 250 s used up"), "{how}");
                }
                other => panic!("{other:?}"),
            }
        }

        /// A clock that reads out `secs` one by one (the last one for ever), so a test says how long each try took.
        struct Scripted(std::cell::RefCell<Vec<u64>>);
        impl Clock for Scripted {
            fn elapsed(&self) -> Duration {
                let mut v = self.0.borrow_mut();
                let now = if v.len() > 1 { v.remove(0) } else { v[0] };
                Duration::from_secs(now)
            }
            fn sleep(&mut self, _: Duration) {}
        }

        #[test]
        fn a_try_gets_only_what_is_left_of_the_total() {
            let d = tempfile::tempdir().unwrap();
            let base = curl(d.path(), "exit 28").timeout(Duration::from_secs(10));
            // Reads: the start; try 1's limit; the check after try 1 (4 s spent); try 2's limit (4 s); the check after try 2.
            let mut clock = Scripted(std::cell::RefCell::new(vec![0, 0, 4, 4, 100]));
            let mut log = Vec::new();
            let _ = fetch(&HashMap::new(), &base, "https://h/x", &d.path().join("g"), &mut clock, &mut log);
            let log = String::from_utf8(log).unwrap();
            assert!(log.contains("try 1/4 of https://h/x (limit 10 s)"), "{log}");
            assert!(log.contains("try 2/4 of https://h/x (limit 6 s)"), "{log}");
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

//! The one place that names the CI server (Gitea) and decides which one a reader talks to (ER-14, ER-22).
//!
//! Every reader of CI runs gets its server from [`resolve`]: the explicit value, else `GITHUB_SERVER_URL`, else the family's real server
//! ([`REAL`]). Under a test run the real server is refused ([`under_test`]): a test that reached it would hold for the whole
//! [`crate::wait::READ_HOLD`] when Gitea is down (2026-11-28: `plan --ci` run as a push without `GITHUB_SERVER_URL` held every such
//! test 300 s and the member audits timed out for everyone). The same refusal stands at the one transport ([`check_url`], called by
//! `wait::CurlOnce`), which also covers the command-line defaults ([`REAL`] as a clap default). A test sets `GITHUB_SERVER_URL` to
//! `paddock_testkit::ci_server::url()`.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
use paddock_ci_config::settings::PADDOCK_TEST_RUN;

/// The family's Gitea server.
pub const REAL: &str = "https://dev.decryptology.net";

/// The host of [`REAL`].
pub fn host() -> &'static str {
    REAL.trim_start_matches("https://")
}

/// The family's repository on that server (`owner/name`): the default of every `--repo` flag and of a missing `GITHUB_REPOSITORY`.
pub const REPO: &str = "decryp7/paddock";

/// The variable `paddock_testkit::TestCommand` gives every child (its `TEST_RUN_VAR`; a unit test below checks they agree): the kit clears
/// the environment, so the programs a test starts never inherit nextest's own marker.
pub const TEST_RUN_VAR: &str = PADDOCK_TEST_RUN.name;

/// The variables only a test run carries: the kit's marker ([`TEST_RUN_VAR`], on every program a test starts) and nextest's
/// `NEXTEST_RUN_ID` (every test process of a nextest run). `RUST_TEST_THREADS` is not one: it is a thread setting that libtest reads and
/// cargo never sets; throttle and the shim gave it to every command they ran as its share of the cores (until user decisions 605 to 607), so
/// a command under throttle was taken for a test and refused the real CI server (8 branches not measured after train bl).
pub const TEST_MARKERS: [&str; 2] = [TEST_RUN_VAR, "NEXTEST_RUN_ID"];

/// Whether this process is a test run: a unit test of this crate is a `cfg(test)` build, any other test process carries one of
/// [`TEST_MARKERS`]. The one test-run guard of this crate: every refusal of a real service under a test reads it.
pub fn under_test(env: &dyn Fn(&str) -> Option<String>) -> bool {
    cfg!(test) || TEST_MARKERS.iter().any(|k| env(k).is_some())
}

/// The refusal text.
fn refusal(what: &str) -> String {
    format!(
        "a test reached the real CI server ({what}): set GITHUB_SERVER_URL to a stand-in (paddock_testkit::ci_server::url()) \
         or pass a fake server; tests never reach a real service (ER-14)"
    )
}

/// Whether `url` is on the real server's host.
fn is_real(url: &str) -> bool {
    let rest = url.trim().trim_start_matches("https://").trim_start_matches("http://");
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit('@').next().unwrap_or("");
    host.split(':')
        .next()
        .is_some_and(|h| h.eq_ignore_ascii_case("dev.decryptology.net"))
}

/// `Err` (the refusal) when `url` is on the real server and `env` says this is a test run.
pub fn check_with(url: &str, env: &dyn Fn(&str) -> Option<String>) -> Result<(), String> {
    if is_real(url) && under_test(env) {
        Err(refusal(url))
    } else {
        Ok(())
    }
}

/// [`check_with`] over the process environment: the transport's guard.
pub fn check_url(url: &str) -> Result<(), String> {
    check_with(url, &|k| crate::process_env::var(k).filter(|v| !v.is_empty()))
}

/// The server a reader talks to: `explicit` (a flag), else `GITHUB_SERVER_URL`, else [`REAL`]; the real server is an `Err` under a
/// test run.
pub fn resolve(explicit: Option<String>, env: &dyn Fn(&str) -> Option<String>) -> Result<String, String> {
    let server = explicit.or_else(|| env("GITHUB_SERVER_URL")).unwrap_or_else(|| REAL.to_string());
    check_with(&server, env).map(|()| server)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str) -> Option<String> {
        None
    }

    /// Positive control for the guard: the real default is refused with the message that names the fix, in this test build.
    #[test]
    fn the_real_default_is_refused_under_a_test() {
        let err = resolve(None, &none).unwrap_err();
        assert!(
            err.contains("a test reached the real CI server") && err.contains("paddock_testkit::ci_server::url()"),
            "{err}"
        );
    }

    #[test]
    fn the_marker_is_the_test_kits() {
        assert_eq!(TEST_RUN_VAR, paddock_testkit::process::TEST_RUN_VAR);
        assert!(paddock_testkit::process::allowed_names().contains(&TEST_RUN_VAR));
    }

    #[test]
    fn a_stand_in_or_an_explicit_fake_is_accepted() {
        let env = |k: &str| (k == "GITHUB_SERVER_URL").then(|| "http://127.0.0.1:9".to_string());
        assert_eq!(resolve(None, &env).unwrap(), "http://127.0.0.1:9");
        assert_eq!(
            resolve(Some("https://gitea.invalid".into()), &none).unwrap(),
            "https://gitea.invalid"
        );
    }

    #[test]
    fn every_spelling_of_the_real_host_is_refused() {
        for url in [
            REAL,
            "https://dev.decryptology.net/",
            "http://DEV.decryptology.net:3000/x",
            "https://u:p@dev.decryptology.net",
        ] {
            assert!(check_with(url, &none).is_err(), "{url}");
        }
        for url in [
            "http://127.0.0.1:1",
            "https://dev.decryptology.net.evil.invalid",
            "https://notdev.decryptology.net",
        ] {
            assert!(check_with(url, &none).is_ok(), "{url}");
        }
    }
}

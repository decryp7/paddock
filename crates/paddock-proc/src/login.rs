//! The user's login-shell `PATH` for a supervised service.
//!
//! launchd and the systemd user manager start a service with a minimal `PATH`, so tools in Homebrew, nvm or a Python venv
//! are not found. The service asks the user's login shell (`$SHELL -l -i -c`, bounded output, timeout) for the `PATH` a
//! terminal has and merges it in front of its own, once, at start. Parsing and merging are pure; running the shell is thin.
#![cfg_attr(
    not(test),
    deny(
        clippy::let_underscore_must_use,
        clippy::let_underscore_future,
        clippy::let_underscore_untyped
    )
)]

use crate::{Limits, Outcome, Output, command, run_bounded};
use paddock_env::{There, there};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long one attempt to ask the shell may take (an `.zshrc` that hangs must not hang the service).
pub const SHELL_TIMEOUT: Duration = Duration::from_secs(5);
/// Longest `PATH` accepted from a shell.
pub const MAX_PATH_LEN: usize = 32 * 1024;
const BEGIN: &str = "__PADDOCK_PATH_BEGIN__";
const END: &str = "__PADDOCK_PATH_END__";

/// The shell script that prints `$PATH` between markers (banners and prompts printed by rc files are ignored).
pub fn probe_script() -> String {
    format!("printf '%s%s%s' '{BEGIN}' \"$PATH\" '{END}'")
}

/// Extracts the `PATH` from a shell's output: bounded, absolute entries only, no control characters.
pub fn parse_probe_output(out: &str) -> Option<String> {
    let start = out.find(BEGIN)? + BEGIN.len();
    let len = out[start..].find(END)?;
    let raw = &out[start..start + len];
    if raw.len() > MAX_PATH_LEN || raw.chars().any(char::is_control) {
        return None;
    }
    let kept: Vec<&str> = raw.split(':').filter(|p| p.starts_with('/')).collect();
    (!kept.is_empty()).then(|| kept.join(":"))
}

/// The shells to try: `$SHELL` if it is an absolute path to a file, then the platform's usual ones.
pub fn shell_candidates(
    shell_var: Option<&str>,
    macos: bool,
    exists: impl Fn(&Path) -> bool,
) -> Vec<PathBuf> {
    let usual: &[&str] = if macos {
        &["/bin/zsh", "/bin/bash"]
    } else {
        &["/bin/bash", "/bin/sh"]
    };
    let mut out: Vec<PathBuf> = Vec::new();
    for s in shell_var.into_iter().chain(usual.iter().copied()) {
        let p = PathBuf::from(s);
        if p.is_absolute() && exists(&p) && !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// Asks `shell` for its `PATH`: first as a login interactive shell (so `~/.zshrc`, where nvm and friends usually live,
/// runs), then as a plain login shell. `None` if neither answers within `timeout` (each attempt).
pub fn ask_shell(shell: &Path, timeout: Duration) -> Option<String> {
    let script = probe_script();
    for flags in [&["-l", "-i", "-c"][..], &["-l", "-c"][..]] {
        let mut cmd = command(shell);
        cmd.args(flags).arg(&script).env("TERM", "dumb");
        // clock: matter — a person waits for the window, and without an answer the usual PATH holds
        let out = match run_bounded(cmd, Limits::new(timeout).max_output(64 * 1024)) {
            Ok(out) => out,
            Err(e) => {
                log::warn!("{} could not be asked for its PATH: {e}", shell.display());
                continue;
            }
        };
        if let Some(path) = path_in(&out, shell) {
            return Some(path);
        }
    }
    None
}

/// The `PATH` in what `shell` has said. It counts when its end mark came, whatever else is missing.
fn path_in(out: &Output, shell: &Path) -> Option<String> {
    if !matches!(out.outcome, Outcome::Exited(_)) {
        return None;
    }
    match out.stdout().up_to(END) {
        Ok(said) => said.as_deref().and_then(parse_probe_output),
        Err(cut) => {
            log::warn!("The PATH of {} is not known: {cut}", shell.display());
            None
        }
    }
}

/// The login `PATH` of this machine's user, `None` when no shell answers (and always on Windows, where services use
/// the user's environment block).
pub fn login_path() -> Option<String> {
    if cfg!(windows) {
        return None;
    }
    let shell_var = paddock_env::var("SHELL");
    login_path_from(
        shell_var.as_deref(),
        cfg!(target_os = "macos"),
        is_shell,
        SHELL_TIMEOUT,
    )
}

/// Whether there is a file at `path`. One that cannot be looked at is said, and another shell is asked.
fn is_shell(path: &Path) -> bool {
    match there(path.metadata()) {
        There::Yes(m) => m.is_file(),
        There::No => false,
        There::NotKnown(e) => {
            log::warn!(
                "{} is not asked for its PATH, because it cannot be looked at: {e}",
                path.display()
            );
            false
        }
    }
}

/// [`login_path`] with the machine's facts given: `$SHELL`, whether this is macOS, which shell files exist and how long
/// each shell may take.
pub fn login_path_from(
    shell_var: Option<&str>,
    macos: bool,
    exists: impl Fn(&Path) -> bool,
    timeout: Duration,
) -> Option<String> {
    shell_candidates(shell_var, macos, exists)
        .iter()
        .find_map(|s| ask_shell(s, timeout))
}

/// Merges the login shell's `PATH` in front of the inherited one, dropping duplicates and empty entries. `sep` is the
/// target OS's list separator. The caller sets the result as `PATH` once, at start, before its threads read the
/// environment (this crate does not mutate the environment).
pub fn merge_path(login: &str, inherited: &str, sep: char) -> String {
    let mut seen: Vec<&str> = Vec::new();
    for part in login.split(sep).chain(inherited.split(sep)) {
        if !part.is_empty() && !seen.contains(&part) {
            seen.push(part);
        }
    }
    seen.join(&sep.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shell_that_cannot_be_looked_at_is_not_asked_and_named() {
        let t = tempfile::tempdir().unwrap();
        crate::testchild::log_lines();
        assert!(is_shell(&std::env::current_exe().unwrap()));
        assert!(!is_shell(t.path()));
        assert!(!is_shell(&t.path().join("no such shell")));
        assert_eq!(crate::testchild::log_lines(), Vec::<String>::new());
        assert!(!is_shell(&t.path().join("z\0sh")));
        let said = crate::testchild::log_lines().join("\n");
        assert!(said.contains("cannot be looked at"), "{said}");
    }

    #[cfg(unix)]
    #[test]
    fn a_shell_that_cannot_be_started_is_named() {
        crate::testchild::log_lines();
        assert_eq!(
            ask_shell(&std::env::temp_dir(), Duration::from_secs(60)),
            None
        );
        let said = crate::testchild::log_lines().join("\n");
        assert!(said.contains("could not be asked for its PATH"), "{said}");
    }

    /// A start file that leaves a program behind which holds the output: the run is over at its limit, and what is there is not known to be whole.
    /// `each_stream_says_for_itself_whether_it_is_whole` in `run.rs` shows that a real run ends so.
    #[test]
    fn an_answer_counts_also_when_a_program_left_behind_holds_the_output() {
        let held = |said: &str| Output::fake(Outcome::fake_exit(0), said, "").held();
        let asked = Path::new("/bin/a-shell");
        crate::testchild::log_lines();
        let whole = held(&format!("{BEGIN}/a:/b{END}"));
        assert_eq!(path_in(&whole, asked).as_deref(), Some("/a:/b"));
        assert_eq!(crate::testchild::log_lines(), Vec::<String>::new());
        assert_eq!(path_in(&held(&format!("{BEGIN}/a:/b")), asked), None);
        let said = crate::testchild::log_lines().join("\n");
        assert!(said.contains("left behind"), "{said}");
    }

    /// A start file that prints a lot doesn't cost the `PATH` when it came.
    #[cfg(unix)]
    #[test]
    fn an_answer_counts_when_its_end_came_whatever_else_is_cut() {
        let t = tempfile::tempdir().unwrap();
        let ask = |lines: &str| {
            let shell = t.path().join("shell");
            paddock_testkit::exe::write_program(&shell, format!("#!/bin/sh\nsleep 3\n{lines}\n"))
                .unwrap();
            crate::testchild::log_lines();
            (
                ask_shell(&shell, Duration::from_secs(60)),
                crate::testchild::log_lines().join("\n"),
            )
        };
        let much = "printf '%0100000d' 0";
        let path = format!("printf '{BEGIN}/a:/b{END}'");
        assert_eq!(ask(&path).0.as_deref(), Some("/a:/b"));
        let found = ask(&format!("{path}; {much}")).0;
        assert_eq!(found.as_deref(), Some("/a:/b"));
        // The end didn't come: nobody knows the `PATH`, and the log says why.
        let (none, said) = ask(&format!("{much}; {path}"));
        assert_eq!(none, None);
        assert!(said.contains("more than 65536 bytes"), "{said}");
    }

    #[test]
    fn the_path_is_taken_from_between_the_markers() {
        let out =
            format!("welcome banner\n{BEGIN}/home/u/.nvm/bin:/opt/homebrew/bin:rel/bin:{END}\nbye");
        assert_eq!(
            parse_probe_output(&out).unwrap(),
            "/home/u/.nvm/bin:/opt/homebrew/bin"
        );
        assert_eq!(parse_probe_output("no markers"), None);
        assert_eq!(
            parse_probe_output(&format!("{BEGIN}/a")),
            None,
            "unterminated"
        );
        assert_eq!(parse_probe_output(&format!("{BEGIN}{END}")), None, "empty");
        assert_eq!(
            parse_probe_output(&format!("{BEGIN}rel:also/rel{END}")),
            None,
            "no absolute entry"
        );
        assert_eq!(
            parse_probe_output(&format!("{BEGIN}/a\u{7}b{END}")),
            None,
            "control characters"
        );
        assert_eq!(
            parse_probe_output(&format!("{BEGIN}{}{END}", "/a:".repeat(MAX_PATH_LEN))),
            None,
            "too long"
        );
    }

    #[test]
    fn the_script_prints_between_the_markers() {
        let s = probe_script();
        assert!(s.contains(BEGIN) && s.contains(END) && s.contains("$PATH"));
    }

    #[test]
    fn paths_merge_without_duplicates_or_empty_entries() {
        assert_eq!(merge_path("/a:/b::/c", "/c:/d:/a", ':'), "/a:/b:/c:/d");
        assert_eq!(merge_path("", "/x", ':'), "/x");
        assert_eq!(merge_path("C:\\a", "C:\\b;C:\\a", ';'), "C:\\a;C:\\b");
    }

    #[cfg(unix)]
    #[test]
    fn shells_are_absolute_existing_and_unique() {
        let exists = |p: &Path| p == Path::new("/bin/zsh") || p == Path::new("/opt/fish");
        assert_eq!(
            shell_candidates(Some("/opt/fish"), true, exists),
            vec![PathBuf::from("/opt/fish"), PathBuf::from("/bin/zsh")]
        );
        assert_eq!(
            shell_candidates(Some("zsh"), true, exists),
            vec![PathBuf::from("/bin/zsh")]
        );
        assert_eq!(
            shell_candidates(Some("/bin/zsh"), true, exists),
            vec![PathBuf::from("/bin/zsh")]
        );
        assert!(shell_candidates(None, false, |_| false).is_empty());
    }

    #[cfg(unix)]
    mod shells {
        use super::*;

        use paddock_testkit::{Actions, Case, Spawn, StandIn};

        fn path_of(stand_in: StandIn) -> PathBuf {
            stand_in.install().unwrap().program().to_path_buf()
        }

        #[test]
        fn a_login_shells_path_is_taken_and_its_noise_ignored() {
            let d = tempfile::tempdir().unwrap();
            let sh = path_of(
                StandIn::new(d.path(), "fakezsh")
                    .stdout("banner")
                    .stdout(&format!("{BEGIN}/home/u/.nvm/bin:/opt/homebrew/bin{END}")),
            );
            assert_eq!(
                ask_shell(&sh, Duration::from_secs(60)).unwrap(),
                "/home/u/.nvm/bin:/opt/homebrew/bin"
            );
        }

        #[test]
        fn an_interactive_failure_falls_back_to_a_plain_login_shell() {
            let d = tempfile::tempdir().unwrap();
            let sh = path_of(
                StandIn::new(d.path(), "fakesh")
                    .stdout(&format!("{BEGIN}/plain/bin{END}"))
                    .when(&Case::new().has_arg("-i"), Actions::new().exit(1)),
            );
            assert_eq!(
                ask_shell(&sh, Duration::from_secs(60)).unwrap(),
                "/plain/bin"
            );
        }

        #[test]
        fn a_shell_that_prints_junk_or_is_missing_gives_none() {
            let d = tempfile::tempdir().unwrap();
            let junk = path_of(StandIn::new(d.path(), "junk").stdout("nothing useful"));
            assert_eq!(ask_shell(&junk, Duration::from_secs(60)), None);
            assert_eq!(
                ask_shell(&d.path().join("missing"), Duration::from_secs(60)),
                None
            );
        }

        #[test]
        fn the_first_candidate_shell_that_answers_gives_the_login_path() {
            let d = tempfile::tempdir().unwrap();
            let junk = path_of(StandIn::new(d.path(), "junk").stdout("nothing useful"));
            let good =
                path_of(StandIn::new(d.path(), "good").stdout(&format!("{BEGIN}/login/bin{END}")));
            let junk_path = junk.to_string_lossy().into_owned();
            let good_path = good.to_string_lossy().into_owned();
            // `$SHELL` is tried first and the usual shells are only used where they exist.
            let only_ours = |p: &Path| p == junk || p == good;
            assert_eq!(
                login_path_from(Some(&junk_path), false, only_ours, Duration::from_secs(60)),
                None
            );
            let both = |p: &Path| p == junk || p == good;
            let shells = shell_candidates(Some(&good_path), false, both);
            assert_eq!(shells, std::slice::from_ref(&good));
            assert_eq!(
                login_path_from(Some(&good_path), false, both, Duration::from_secs(60)).as_deref(),
                Some("/login/bin")
            );
        }

        #[test]
        fn a_hanging_shell_gives_none_in_time_and_leaves_nothing_behind() {
            let d = tempfile::tempdir().unwrap();
            let marker = d.path().file_name().unwrap().to_string_lossy().into_owned();
            // Both stand-ins sit in the folder the marker names, so their command lines hold it for the leak check to find; the
            // timeout ends the tree.
            path_of(StandIn::new(d.path(), "hang-child").sleeps(Duration::from_secs(120)));
            let hang = path_of(
                StandIn::new(d.path(), "hang")
                    .spawns(&Spawn::new("hang-child"))
                    .sleeps(Duration::from_secs(120)),
            );
            // Both attempts end at their timeout (a hanging shell gives no PATH); what counts is the outcome and that the
            // trees are gone, not how long it took.
            assert_eq!(ask_shell(&hang, Duration::from_millis(400)), None);
            let left: Vec<crate::ProcessId> = crate::processes_mentioning(&marker)
                .unwrap()
                .into_iter()
                .filter(|p| !p.has_ended())
                .collect();
            assert!(left.is_empty(), "left behind: {left:?}");
        }
    }
}

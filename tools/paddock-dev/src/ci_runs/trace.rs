// ci-runs-reader: fetches the Playwright traces of failed tries from a run's artifacts; it gives no pass/fail verdict (`ci trace`)
//! `ci trace <run> <test>`: the Playwright trace of a failed try (user decision 389, 2026-12-12).
//!
//! A flake seen as one FLAKY line in a CI log has no trace in it; the cause is read from the trace. Every CI leg that runs Playwright
//! uploads its results folder when the leg fails (ci.yml: `<app>-<leg>-results-<n>`, the ui job's `e2e-webkit-results`), and Playwright
//! keeps the trace and error context of every failed try there (`trace: retain-on-failure`, `paddockTrace`), also of a try that passed on
//! its retry: [`is_results_artifact`] names those artifacts. This command lists the run's artifacts, downloads those, and writes the entries whose test folder matches
//! the title it was given (Playwright names a test's folder from its title, [`test_slug`]) under `--out`. Open one with
//! `npx playwright show-trace <path>`.
//!
//! Read-only on the server: two GETs per artifact through the one [`Client`], whose token travels in a header and is never printed
//! (ER-54: names inside an artifact are data, [`safe_entry`] keeps every written file under `--out`). An artifact the server expired,
//! and a run with no trace artifact at all, are said, never a silent empty answer (ER-33, ER-51).

use super::client::Client;
use crate::ci_runs::artifact::{unzip_one, zip_names};
use std::path::{Path, PathBuf};

/// What the results artifacts of the browser legs are called (ci.yml): an app leg's `<app>-<leg>-results-<n>` and the ui job's
/// `e2e-webkit-results` all hold `-results`; the golden pictures (`chart-goldens-linux`) and the job records do not.
pub fn is_results_artifact(name: &str) -> bool {
    name.contains("-results")
}

/// The largest artifact taken (a trace is a few MiB; this bounds a wrong or hostile one).
pub const MAX_ARTIFACT_BYTES: u64 = 256 << 20;
/// The largest single entry taken from an artifact.
pub const MAX_ENTRY_BYTES: u64 = 128 << 20;
/// The files of a test's folder that are kept: the trace and what the failure said.
pub const WANTED: [&str; 2] = ["trace.zip", "error-context.md"];

/// One file written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wrote {
    /// The artifact it came from.
    pub artifact: String,
    /// Its path inside the artifact.
    pub entry: String,
    /// Where it was written.
    pub path: PathBuf,
}

/// What the command found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Files written for the test; `refused` says what was found and not taken (an expired artifact, an unsafe path), with the reason.
    Fetched {
        /// The files.
        wrote: Vec<Wrote>,
        /// What was not taken, and why.
        refused: Vec<String>,
    },
    /// Trace artifacts exist but none holds the test: the test folders they hold (to pick a title from).
    NoMatch {
        /// The test folders there are, each as `<artifact>: <folder>`.
        known: Vec<String>,
        /// What was not taken, and why.
        refused: Vec<String>,
    },
    /// The run has no trace artifact: no failed try on a leg that keeps them, an older run, or the retention ended.
    NoArtifact(String),
}

/// How Playwright names a test's folder: the title lowercased with every run of other characters as one `-`.
pub fn test_slug(test: &str) -> String {
    let mut slug = String::new();
    for c in test.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.trim_matches('-').to_string()
}

/// The path an artifact entry is written to under the output folder, or `None` for a name that is not a plain relative path: an
/// absolute path, a drive, a backslash, an empty, `.` or `..` part, or a control character (a zip entry's name is foreign text, ER-54).
pub fn safe_entry(entry: &str) -> Option<PathBuf> {
    if entry.is_empty() || entry.starts_with('/') || entry.contains('\\') || entry.chars().any(char::is_control) {
        return None;
    }
    let mut path = PathBuf::new();
    for part in entry.split('/') {
        if part.is_empty() || part == "." || part == ".." || part.contains(':') {
            return None;
        }
        path.push(part);
    }
    Some(path)
}

/// The folder a trace file sits in and the file's name: `a/b/trace.zip` is (`b`, `trace.zip`); a file at the root has no folder.
fn folder_and_file(entry: &str) -> Option<(&str, &str)> {
    let (dir, file) = entry.rsplit_once('/').map_or(("", entry), |(d, f)| (d, f));
    let folder = dir.rsplit('/').next().unwrap_or("");
    (!folder.is_empty() && WANTED.contains(&file)).then_some((folder, file))
}

/// Downloads the run's trace artifacts and writes the entries of `test` under `out/<run>/<artifact>/`.
pub fn fetch(client: &mut Client, run: u64, test: &str, out: &Path) -> Result<Outcome, String> {
    let slug = test_slug(test);
    if slug.is_empty() {
        return Err("the test title has no letters or digits to match a folder by".into());
    }
    let all = client
        .all_run_artifacts(run)?
        .ok_or_else(|| format!("the server has no artifact list for run {run}"))?;
    let traces: Vec<_> = all.iter().filter(|a| is_results_artifact(&a.name)).collect();
    if traces.is_empty() {
        // The list of a run that doesn't exist is empty, not a 404 (seen 30 December 2026).
        client.run(run)?.ok_or_else(|| format!("the server has no run {run}"))?;
        return Ok(Outcome::NoArtifact(format!(
            "run {run} has no results artifact (`<app>-<leg>-results-<n>` or `e2e-webkit-results`): no browser leg failed, or the retention ended"
        )));
    }
    let (mut wrote, mut refused, mut known) = (Vec::new(), Vec::new(), Vec::new());
    for a in traces {
        if a.expired {
            refused.push(format!("{}: expired on the server (the retention ended), not downloaded", a.name));
            continue;
        }
        let zip = client
            .artifact_zip(a.id, MAX_ARTIFACT_BYTES)
            .map_err(|e| format!("artifact {} cannot be downloaded: {e}", a.name))?
            .ok_or_else(|| format!("artifact {}: the download is gone (expired)", a.name))?;
        for entry in zip_names(&zip).map_err(|e| format!("artifact {}: {e}", a.name))? {
            let Some((folder, _)) = folder_and_file(&entry) else { continue };
            let label = format!("{}: {folder}", a.name);
            if !known.contains(&label) {
                known.push(label);
            }
            if !folder.contains(&slug) {
                continue;
            }
            let Some(rel) = safe_entry(&entry) else {
                refused.push(format!("{}: the entry {entry:?} is not a plain relative path, not written", a.name));
                continue;
            };
            let bytes = unzip_one(&zip, &entry, MAX_ENTRY_BYTES).map_err(|e| format!("artifact {}: {e}", a.name))?;
            let path = out.join(run.to_string()).join(&a.name).join(rel);
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            }
            std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
            wrote.push(Wrote {
                artifact: a.name.clone(),
                entry,
                path,
            });
        }
    }
    if wrote.is_empty() {
        known.sort();
        return Ok(Outcome::NoMatch { known, refused });
    }
    Ok(Outcome::Fetched { wrote, refused })
}

#[cfg(test)]
mod tests {
    use super::super::testutil::Fake;
    use super::*;

    const TRAY: &str = "the tray dropdown renders the chosen widgets";

    fn dir_of(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs").join(name)
    }

    fn out() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    /// The recorded shape of a run's artifact list (Gitea's own fields) with the results artifacts of three legs, one expired, and a job
    /// record that holds none; the zips are invented (docs/testing/ci-replay.md: re-record from the first real run that has one).
    fn served() -> Fake {
        Fake::from_dir(&dir_of("e2e-trace-artifact"), "example/paddock")
    }

    fn client(f: &mut Fake) -> Client<'_> {
        Client::new(f, "https://gitea.invalid", "example/paddock", "SECRET-TOKEN-VALUE")
    }

    #[test]
    fn a_test_title_is_the_slug_playwright_names_its_folder_by() {
        assert_eq!(test_slug(TRAY), "the-tray-dropdown-renders-the-chosen-widgets");
        assert_eq!(
            test_slug("  Flows › Inventory: draws the slots, hints & a table "),
            "flows-inventory-draws-the-slots-hints-a-table"
        );
        assert_eq!(test_slug("***"), "");
    }

    #[test]
    fn the_trace_and_error_context_of_the_named_test_come_from_every_leg_that_has_them() {
        let (mut f, dir) = (served(), out());
        let done = fetch(&mut client(&mut f), 9300, TRAY, dir.path()).unwrap();
        let Outcome::Fetched { wrote, refused } = done else {
            panic!("{done:?}")
        };
        let mut got: Vec<(String, String)> = wrote.iter().map(|w| (w.artifact.clone(), w.entry.clone())).collect();
        got.sort();
        assert_eq!(
            got,
            vec![
                (
                    "dyno-e2e-results-0".to_string(),
                    "flows-screens-the-tray-dropdown-renders-the-chosen-widgets-chromium/error-context.md".to_string()
                ),
                (
                    "dyno-e2e-results-0".to_string(),
                    "flows-screens-the-tray-dropdown-renders-the-chosen-widgets-chromium/trace.zip".to_string()
                ),
                (
                    "spotter-webkit-results-7".to_string(),
                    "flows-screens-the-tray-dropdown-renders-the-chosen-widgets-chromium/trace.zip".to_string()
                ),
            ],
            "the inventory test's folder and the job record are not taken"
        );
        let trace = wrote
            .iter()
            .find(|w| w.artifact == "dyno-e2e-results-0" && w.entry.ends_with("trace.zip"))
            .unwrap();
        assert!(trace.path.starts_with(dir.path().join("9300")), "{:?}", trace.path);
        assert_eq!(
            std::fs::read(&trace.path).unwrap(),
            b"invented trace bytes: the tray test, first try"
        );
        // The stored (not deflated) zip reads the same.
        let stored = wrote.iter().find(|w| w.artifact == "spotter-webkit-results-7").unwrap();
        assert_eq!(std::fs::read(&stored.path).unwrap(), b"stored entry: the same name in a stored zip");
        // The expired artifact is said, with its name, and never downloaded (the fake has no zip for it: a download would be a 404 error).
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert!(
            refused[0].contains("dyno-e2e-results-1") && refused[0].contains("expired"),
            "{refused:?}"
        );
    }

    #[test]
    fn a_title_no_folder_holds_lists_the_test_folders_there_are() {
        let (mut f, dir) = (served(), out());
        let done = fetch(&mut client(&mut f), 9300, "a test that was never run", dir.path()).unwrap();
        let Outcome::NoMatch { known, .. } = done else { panic!("{done:?}") };
        assert!(
            known.contains(&"dyno-e2e-results-0: flows-inventory-draws-the-slots-hints-and-a-table-view-chromium".to_string()),
            "{known:?}"
        );
        assert!(known.iter().any(|k| k.contains("the-tray-dropdown")), "{known:?}");
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            0,
            "nothing is written for a title that matched nothing"
        );
    }

    #[test]
    fn a_run_with_no_trace_artifact_says_so_and_is_not_an_empty_answer() {
        let mut f = Fake::from_dir(&dir_of("plan-record-artifact"), "example/paddock");
        let dir = out();
        let done = fetch(&mut client(&mut f), 9272, TRAY, dir.path()).unwrap();
        let Outcome::NoArtifact(why) = done else { panic!("{done:?}") };
        assert!(why.contains("9272") && why.contains("-results"), "{why}");
    }

    #[test]
    fn a_run_the_server_does_not_know_is_an_error_not_a_pass() {
        let (mut f, dir) = (served(), out());
        let e = fetch(&mut client(&mut f), 1, TRAY, dir.path()).unwrap_err();
        assert!(e.contains("run 1"), "{e}");
    }

    #[test]
    fn the_token_is_in_no_line_the_command_returns() {
        let (mut f, dir) = (served(), out());
        // A trace artifact whose download the server does not have: the error names the artifact, never the token.
        f.json(
            "https://gitea.invalid/api/v1/repos/example/paddock/actions/runs/9301/artifacts?limit=50&page=1",
            serde_json::json!({"total_count": 1, "artifacts": [{"id": 98001, "name": "dyno-e2e-results-0", "expired": false}]}),
        );
        let e = fetch(&mut client(&mut f), 9301, TRAY, dir.path()).unwrap_err();
        assert!(e.contains("dyno-e2e-results-0") && !e.contains("SECRET-TOKEN-VALUE"), "{e}");
        let mut f = served();
        let done = fetch(&mut client(&mut f), 9300, TRAY, dir.path()).unwrap();
        assert!(!format!("{done:?}").contains("SECRET-TOKEN-VALUE"));
    }

    #[test]
    fn an_entry_name_stays_under_the_output_folder_or_is_refused() {
        assert_eq!(safe_entry("a/b/trace.zip"), Some(PathBuf::from("a/b/trace.zip")));
        assert_eq!(
            safe_entry("playwright-results/x/trace.zip"),
            Some(PathBuf::from("playwright-results/x/trace.zip"))
        );
        for bad in [
            "../x/trace.zip",
            "a/../../x",
            "/etc/passwd",
            "a\\b\\trace.zip",
            "C:/x/trace.zip",
            "a//b",
            "",
            "a/\0/b",
            "a/./b",
        ] {
            assert_eq!(safe_entry(bad), None, "{bad:?}");
        }
    }
}

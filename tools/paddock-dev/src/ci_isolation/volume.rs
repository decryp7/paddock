//! The macOS volume access check of `acquire` (user decision 419; the shell twin is `volume_check` in conformance/ci/job-isolation.sh).
//!
//! On 2026-12-14 the Mac runner lost its access to the external work volume in the middle of a job (`Operation not permitted`, also in
//! the runner's own teardown; rule 54 run 10353): macOS privacy control (Removable Volumes), not code. `acquire` is a job's first step,
//! so it reads and writes the work folder, the job temp folder and the CI home first and fails at once with one `::error::` naming the
//! cause and the next step, instead of a later step failing with a message about something else. A check changes nothing (ER-45): the
//! probe file is removed at once, and a folder that does not exist is skipped (the caller's own checks name it).

use super::{Ctx, R, Stop};
use std::io::ErrorKind;
use std::path::Path;

/// The one error line, in the same words as the shell twin.
pub(super) fn lost(what: &str, why: &str) -> Stop {
    Stop::line(
        1,
        format!(
            "::error::job-isolation: Removable Volumes access lost for the runner: {what} ({why}); re-grant it in System Settings > Privacy & Security (Removable Volumes and Full Disk Access for the runner), then rerun"
        ),
    )
}

/// Reads and writes each of `folders` (empty names skipped) when the job runs on macOS (`RUNNER_OS`); nothing elsewhere.
pub fn check(ctx: &Ctx, folders: &[&str]) -> R<()> {
    if ctx.get("RUNNER_OS") != Some("macOS") {
        return Ok(());
    }
    for d in folders.iter().filter(|d| !d.is_empty()) {
        // per-item: at most three folders, each read and written once
        let path = Path::new(d);
        match std::fs::read_dir(path) {
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(lost(&format!("cannot read {d}"), &e.to_string())),
        }
        let probe = path.join(format!(".paddock-volume-access.{}", std::process::id()));
        std::fs::File::create(&probe).map_err(|e| lost(&format!("cannot write in {d}"), &e.to_string()))?;
        std::fs::remove_file(&probe).map_err(|e| lost(&format!("cannot remove a file in {d}"), &e.to_string()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::testkit::ctx;
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    #[cfg(unix)]
    fn unreadable(dir: &Path) -> bool {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        // A user who can read it anyway (root) cannot show the failure: the test is then not measured, never a pass (ER-33).
        std::fs::read_dir(dir).is_err()
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_folder_on_macos_is_one_error_naming_the_cause_and_the_next_step() {
        let t = tempfile::tempdir().expect("dir");
        let fake = t.path().join("volume");
        std::fs::create_dir(&fake).expect("mkdir");
        if !unreadable(&fake) {
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");
            paddock_testkit::not_measured!("this user can read a mode 000 folder (root)");
        }
        let d = fake.to_string_lossy().to_string();
        let err = check(&ctx(&[("RUNNER_OS", "macOS")]), &["", &d]).expect_err("must refuse");
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert_eq!(err.code, 1);
        assert!(
            err.text
                .starts_with("::error::job-isolation: Removable Volumes access lost for the runner: cannot read "),
            "{}",
            err.text
        );
        assert!(
            err.text.contains("System Settings > Privacy & Security") && err.text.contains("rerun") && err.text.contains(&d),
            "{}",
            err.text
        );
        // Positive control: the same folder on another OS is not checked, and a missing folder is skipped.
        assert!(check(&ctx(&[("RUNNER_OS", "Linux")]), &[&d]).is_ok());
        assert!(check(&ctx(&[("RUNNER_OS", "macOS")]), &["/nonexistent/paddock-volume"]).is_ok());
    }

    #[test]
    fn a_readable_writable_folder_passes_and_keeps_no_probe_file() {
        let t = tempfile::tempdir().expect("dir");
        let d = t.path().to_string_lossy().to_string();
        check(&ctx(&[("RUNNER_OS", "macOS")]), &[&d]).expect("ok");
        assert_eq!(std::fs::read_dir(t.path()).expect("read").count(), 0);
    }
}

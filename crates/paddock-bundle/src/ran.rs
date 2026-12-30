//! Starting a program of others, and what is said when it didn't do its work. Every start in this crate ends in [`done`] or [`whole`], or
//! says with [`end`] how it ended.

use paddock_proc::{Limits, Outcome, Output, run_bounded};
use std::path::Path;
use std::process::Command;

/// How a run ended, and the program's last words. Both belong together: a program that was killed has said nothing, and the words of one
/// that we ended look like a fault and aren't.
pub(crate) fn end(out: &Output) -> String {
    let how = match (out.unfinished(), &out.outcome) {
        (Some(why), _) => format!("it {why}"),
        (None, Outcome::Exited(status)) => format!("it ended with {status}"),
        (None, other) => format!("it ended with {other:?}"),
    };
    let said = [out.stdout().last_words(), out.stderr().last_words()].concat();
    match said.trim() {
        "" => format!("{how}, and said nothing"),
        said => format!("{how}. Its last words: {said}"),
    }
}

/// The run, when the program ended well.
pub(crate) fn done(out: Output) -> Result<Output, String> {
    if out.success() {
        return Ok(out);
    }
    Err(end(&out))
}

/// All that a program printed that ended well.
pub(crate) fn whole(out: Output) -> Result<String, String> {
    done(out)?.stdout().text().map_err(String::from)
}

/// Starts a program that leaves files behind, with a new folder in `work` for them, and removes that folder again. When the bundler itself
/// is ended, the folder stays, so `work` is never the folder that the packages come into.
pub(crate) fn started(mut asked: Command, work: &Path) -> Result<Output, String> {
    let in_work = |e: std::io::Error| format!("no folder could be made in {}: {e}", work.display());
    let work = std::path::absolute(work).map_err(in_work)?;
    let own = tempfile::tempdir_in(work).map_err(in_work)?;
    let place = own.path().display().to_string();
    asked.env("TMPDIR", own.path());
    let ran = run_bounded(asked, Limits::hang_guarded()).map_err(|e| e.to_string());
    let Err(left) = own.close() else {
        return ran;
    };
    let before = match ran.and_then(done) {
        Ok(_) => String::new(),
        Err(why) => format!("{why}. "),
    };
    Err(format!("{before}{place} could not be removed: {left}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn how_a_program_ended_stands_before_its_words() {
        let ordinary = "Creating 4.0 filesystem\n";
        for (outcome, stdout, stderr, wanted) in [
            (
                Outcome::TimedOut,
                ordinary,
                "",
                "it was ended, because it did not get on within its limits. Its last words: Creating 4.0 filesystem",
            ),
            (
                Outcome::OutputCap,
                "",
                "",
                "it was ended, because it wrote too much, and said nothing",
            ),
        ] {
            let out = Output::fake(outcome, stdout, stderr);
            assert_eq!(end(&out), wanted);
            assert_eq!(done(out.clone()), Err(wanted.into()));
            assert_eq!(whole(out), Err(wanted.into()));
        }
        let failed = Output::fake(Outcome::fake_exit(3), "one\n", "two\n");
        let said = whole(failed).unwrap_err();
        assert!(said.contains(": 3. Its last words: one\ntwo"), "{said}");
        let blind = Output::fake(Outcome::TimedOut, "", "").ended_unknown("no rights");
        let not_known = blind.not_known().unwrap().to_string();
        assert!(end(&blind).contains(&not_known), "{}", end(&blind));

        let good = Output::fake(Outcome::fake_exit(0), "all\n", "a warning\n");
        assert_eq!(whole(good).as_deref(), Ok("all\n"));
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_was_killed_is_called_so() {
        use std::os::unix::process::ExitStatusExt;
        let killed = Outcome::Exited(std::process::ExitStatus::from_raw(9));
        let said = end(&Output::fake(killed, "", ""));
        assert!(said.contains("signal: 9"), "{said}");
        assert!(said.ends_with("and said nothing"), "{said}");
    }

    /// Whatever the program does, its folder is there while it runs and gone afterwards.
    #[cfg(unix)]
    #[test]
    fn a_program_has_a_folder_of_its_own_only_while_it_runs() {
        let work = tempfile::tempdir().unwrap();
        let start = |script: &str| {
            let mut asked = paddock_proc::command("/bin/sh");
            asked.arg("-c").arg(script);
            started(asked, work.path())
        };
        let script = "echo x > \"$TMPDIR/file\" && printf %s \"$TMPDIR\"";
        let first = whole(start(script).unwrap()).unwrap();
        let second = whole(start(script).unwrap()).unwrap();
        assert!(Path::new(&first).starts_with(work.path()), "{first}");
        assert_ne!(first, second);
        let failed = start("echo x > \"$TMPDIR/file\"; echo why >&2; exit 3").unwrap();
        assert!(end(&failed).ends_with("why"), "{}", end(&failed));
        assert!(started(paddock_proc::command("/no/such/program"), work.path()).is_err());
        assert_eq!(std::fs::read_dir(work.path()).unwrap().count(), 0);
        assert!(started(paddock_proc::command("/bin/sh"), &work.path().join("gone")).is_err());
    }
}

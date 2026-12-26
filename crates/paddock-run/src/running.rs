//! The steps that run now, for the line of one that waits.

use crate::safe::Safe;
use paddock_env::held_lock::{HeldLock, Mode, is_held};
use paddock_env::{There, there};
use paddock_proc::cleanup;
use std::sync::atomic::{AtomicU64, Ordering};

/// A step that runs, written down as a file `<root>/running/<pid>.<start>.<n>` with its name, so that one that waits can say who
/// works. Shown, never counted. The step holds a kernel lock on its file for as long as it runs: the lock ends with the process, and holds
/// across containers that share the folder, where a process number says nothing. The file of a step that ended without removing it is not
/// shown and is removed by whoever looks. Removed when the step ends.
#[derive(Debug)]
pub struct RunMark {
    path: std::path::PathBuf,
    _held: HeldLock,
}

impl RunMark {
    pub(crate) fn make(root: &std::path::Path, name: &Safe) -> std::io::Result<RunMark> {
        let dir = root.join("running");
        std::fs::create_dir_all(&dir)?;
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let pid = std::process::id();
        let started = paddock_proc::ProcessId::of(pid).map_or(0, |id| id.started().as_micros());
        let file = format!("{pid}.{started}.{n}");
        // Under a name that no reader takes until it is locked: an unlocked record is one that may be removed.
        let (path, new) = (dir.join(&file), dir.join(format!(".{file}")));
        std::fs::write(&new, name.as_str())?;
        // Shared: on Windows a reader can then still read the name.
        let held = std::fs::File::open(&new)
            .and_then(|f| HeldLock::try_lock(f, Mode::Shared))
            .and_then(|held| held.ok_or_else(|| std::io::Error::other("somebody else holds it")))
            .and_then(|held| std::fs::rename(&new, &path).map(|()| held));
        if held.is_err() {
            cleanup::remove_file_warn(&new);
        }
        Ok(RunMark { path, _held: held? })
    }

    /// The names of the steps that run now: the files that are locked. One that nobody holds is removed; one whose lock cannot be asked for
    /// is shown and kept, because not known is not gone. None of a folder that is not there; an error of one that cannot be read.
    pub(crate) fn running(root: &std::path::Path) -> std::io::Result<Vec<String>> {
        let dir = match there(std::fs::read_dir(root.join("running"))) {
            There::Yes(dir) => dir,
            There::No => return Ok(Vec::new()),
            There::NotKnown(why) => return Err(why),
        };
        let mut names = Vec::new();
        for e in dir {
            let e = e?;
            if e.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let held = std::fs::File::open(e.path()).and_then(|f| is_held(f, Mode::Exclusive));
            match held {
                // One that stays is asked again at the next look.
                Ok(false) => {
                    cleanup::remove_file_warn(&e.path());
                }
                // Gone between the listing and the look.
                Err(why) if why.kind() == std::io::ErrorKind::NotFound => {}
                _ => {
                    // conformance: dropped-error — the step is shown as `?`; that it runs is what counts
                    let said = std::fs::read_to_string(e.path()).unwrap_or_default();
                    names.push(if said.is_empty() { "?".into() } else { said });
                }
            }
        }
        names.sort();
        Ok(names)
    }
}

impl Drop for RunMark {
    fn drop(&mut self) {
        cleanup::remove_file_warn(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A record is alive as long as its file is locked, whatever process number it names: in another container that number is nobody's
    /// or somebody else's.
    #[test]
    fn a_record_of_a_running_step_is_judged_by_its_lock() {
        let dir = tempfile::tempdir().unwrap();
        let running = dir.path().join("running");
        std::fs::create_dir_all(&running).unwrap();
        // No process of this machine has this number.
        let elsewhere = running.join("4000000000.1.0");
        std::fs::write(&elsewhere, "of another container").unwrap();
        let held = HeldLock::try_lock(std::fs::File::open(&elsewhere).unwrap(), Mode::Shared)
            .unwrap()
            .unwrap();
        let mine = RunMark::make(dir.path(), &Safe::from("mine")).unwrap();
        for _ in 0..2 {
            assert_eq!(
                RunMark::running(dir.path()).unwrap(),
                ["mine", "of another container"]
            );
        }
        drop(held);
        drop(mine);
        assert!(RunMark::running(dir.path()).unwrap().is_empty());
        assert!(
            !elsewhere.try_exists().unwrap(),
            "one that nobody holds is removed"
        );
    }
}

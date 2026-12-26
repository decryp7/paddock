//! The one waiting lock of the tool: the exclusive kernel lock of a file, waited for with an end (ER-32).

use paddock_env::held_lock::{Attempt, HeldLock, Mode};
use std::fs::OpenOptions;
use std::path::Path;
use std::time::{Duration, Instant};

/// How often a waiter looks at a held lock again.
const LOCK_POLL: Duration = Duration::from_millis(500);

/// Takes the exclusive kernel lock of the file at `path` (made when missing; its folder must exist), waiting at most `wait` and polling
/// (never blocking forever, ER-32): the one waiting lock of the tool. `busy` words the error when it was not free in time. The file is
/// only a place for the lock: opening it never claims anything by its existence (rule 105). `waiting` runs once, when the lock is first
/// found held (the caller says that a wait starts).
pub fn lock_file(path: &Path, wait: Duration, waiting: impl FnOnce(), busy: impl FnOnce() -> String) -> Result<HeldLock, String> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let deadline = Instant::now() + wait;
    let mut file = file;
    let mut waiting = Some(waiting);
    loop {
        match HeldLock::attempt(file, Mode::Exclusive) {
            Ok(Attempt::Held(held)) => return Ok(held),
            Ok(Attempt::Busy(back)) if Instant::now() < deadline => {
                if let Some(say) = waiting.take() {
                    say();
                }
                file = back;
                std::thread::sleep(LOCK_POLL.min(wait));
            }
            Ok(Attempt::Busy(_)) => return Err(busy()),
            Err(e) => return Err(format!("cannot lock {}: {e}", path.display())),
        }
    }
}

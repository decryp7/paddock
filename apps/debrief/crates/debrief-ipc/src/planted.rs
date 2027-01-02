//! Only on a measure branch: pauses at the steps between an elevated request and its answer, and what the host sees when.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub static STEP: AtomicU32 = AtomicU32::new(0);
/// When the pause of the whole process began, if it holds back its end too.
static BEGAN: Mutex<Option<Instant>> = Mutex::new(None);
pub const PAUSE: Duration = Duration::from_secs(12);

pub const BEFORE_IT_ASKS: u32 = 1;
pub const BEFORE_THE_MARK: u32 = 2;
pub const WHILE_MARKED: u32 = 3;
pub const AFTER_THE_MARK: u32 = 4;
pub const BEFORE_IT_ANSWERS: u32 = 5;
pub const OLD_NUMBER: u32 = 6;
pub const NO_MARK_READ: u32 = 7;
pub const EVERY_CALL_MARKED: u32 = 8;
pub const MARK_IGNORED: u32 = 9;
/// As [`AFTER_THE_MARK`], and the process can't be ended before the pause is over, as one that waits for a disk.
pub const DISK: u32 = 10;
pub const LOST: u32 = 11;

pub fn on(step: u32) -> bool {
    STEP.load(Ordering::SeqCst) == step
}

pub fn said(what: &str) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
    eprintln!("step {}.{:03} {what}", now / 1000 % 100_000, now % 1000);
}

/// The step `what` has come. It lasts for [`PAUSE`] when it is planted.
pub fn at(step: u32, what: &str) {
    said(what);
    if on(step) || step == AFTER_THE_MARK && on(DISK) {
        if on(DISK) {
            *BEGAN.lock().unwrap_or_else(|p| p.into_inner()) = Some(Instant::now());
        }
        std::thread::sleep(PAUSE);
        said("  the planted pause is over");
    }
}

/// The end of a process, which a planted disk holds back.
pub fn ends() {
    let began = *BEGAN.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(left) = began.and_then(|b| PAUSE.checked_sub(b.elapsed())) {
        std::thread::sleep(left);
    }
}

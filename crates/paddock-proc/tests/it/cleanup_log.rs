//! The warn forms of the clean-up helpers name the path, the OS error and the thread's panic message in the log (ER-27).

use paddock_proc::cleanup;
use std::sync::Mutex;

struct Capture;
static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, r: &log::Record) {
        if let Ok(mut l) = LINES.lock() {
            l.push(format!("{} {}", r.level(), r.args()));
        }
        // As a log file does that looks whether another program of the app runs.
        if r.args().to_string().contains(AS_A_HINT) {
            paddock_proc::hint::read_bounded(&a_folder());
        }
    }
    fn flush(&self) {}
}

/// Not the temp folder: its name ends with `\` on Windows, and there a folder that is opened as a file by such a name is "not there".
fn a_folder() -> std::path::PathBuf {
    std::env::current_dir().unwrap()
}

const AS_A_HINT: &str = "cannot be used as a hint";

fn capture() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        log::set_logger(&Capture).expect("this test binary has no other logger");
        log::set_max_level(log::LevelFilter::Debug);
    });
}

/// The warning is made without the lock of what was said last: here the logger asks for a hint itself.
#[test]
fn a_logger_may_read_a_hint_while_a_hint_is_warned_about() {
    capture();
    let (say, done) = std::sync::mpsc::channel();
    let read = || paddock_proc::hint::read_bounded(&a_folder());
    std::thread::spawn(move || say.send(read()));
    let hint = done
        .recv_timeout(paddock_testkit::wait::HANG_GUARD)
        .expect("a warning about a hint never ends");
    assert!(hint.is_none(), "a folder");
    let lines = LINES.lock().unwrap();
    assert_eq!(lines.iter().filter(|l| l.contains(AS_A_HINT)).count(), 1);
}

#[test]
fn a_leftover_and_a_panicked_thread_are_logged_at_warn_with_their_cause() {
    capture();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("plain");
    std::fs::write(&file, b"x").unwrap();
    // a file is not a folder: the OS says why, and the path is named
    cleanup::remove_dir_all_warn(&file);
    // a folder is not a file
    cleanup::remove_file_warn(dir.path());
    // not there is the goal and says nothing
    cleanup::remove_file_warn(&dir.path().join("missing"));
    cleanup::join_warn(
        "the test thread",
        std::thread::spawn(|| panic!("boom from the test")),
    );

    let lines = LINES.lock().unwrap().clone();
    let warns: Vec<&String> = lines
        .iter()
        .filter(|l| l.starts_with("WARN") && !l.contains(AS_A_HINT))
        .collect();
    assert_eq!(warns.len(), 3, "{lines:?}");
    let file_text = file.display().to_string();
    assert!(
        warns[0].contains(&file_text) && warns[0].contains("left"),
        "{}",
        warns[0]
    );
    assert!(
        warns[0].len() > file_text.len() + 30,
        "an OS error text follows the path: {}",
        warns[0]
    );
    assert!(
        warns[1].contains(&dir.path().display().to_string()),
        "{}",
        warns[1]
    );
    assert!(
        warns[2].contains("the test thread") && warns[2].contains("boom from the test"),
        "{}",
        warns[2]
    );
}

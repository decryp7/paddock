//! What the tests of this crate read back from the log. The logger is one per process.

use std::sync::Mutex;

/// A warning about this folder's user makes the logger look at a folder itself, as a log file does that checks where it writes.
pub const ASKS_BACK: &str = "a user whose logger looks too";

struct Kept(Mutex<Vec<String>>);

impl log::Log for Kept {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &log::Record<'_>) {
        let line = format!("{} {}", record.level(), record.args());
        let asks = line.contains(ASKS_BACK);
        self.0.lock().unwrap().push(line);
        if asks {
            let gone = std::path::Path::new("/there/is/no/such/folder");
            assert!(crate::folder::check_data_folder(gone, "the logger").is_err());
        }
    }
    fn flush(&self) {}
}

static KEPT: Kept = Kept(Mutex::new(Vec::new()));

/// Installs the logger; every test that reads [`lines`] calls it.
pub fn capture() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        log::set_logger(&KEPT).expect("this test binary has no other logger");
        log::set_max_level(log::LevelFilter::Warn);
    });
}

/// The lines so far that hold `text`, each as `LEVEL text`.
pub fn lines(text: &str) -> Vec<String> {
    let kept = KEPT.0.lock().unwrap();
    kept.iter().filter(|l| l.contains(text)).cloned().collect()
}

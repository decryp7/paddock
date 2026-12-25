//! One line appended to a file that several writers share.

use std::fmt::Display;
use std::io::Write as _;
use std::path::Path;

/// Appends `line` and its end to the file at `path`, creating it, in one write: threads and processes that append at the same time keep
/// their own lines. `writeln!` on a file makes a write for every part of what it formats, and others come in between.
///
/// A write that the system takes only in part (a full disk) can still leave half a line, and a network share promises none of this.
///
/// # Errors
/// The file cannot be opened or written; a missing folder is one.
pub fn append_line(path: &Path, line: impl Display) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    file.write_all(format!("{line}\n").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line that is formatted in many parts, as a JSON value is.
    struct Parts(u32);

    impl Display for Parts {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            (0..20).try_for_each(|_| write!(f, "{};", self.0))
        }
    }

    #[test]
    fn lines_appended_at_the_same_time_stay_whole() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("shared.log");
        let go = std::sync::Barrier::new(4);
        std::thread::scope(|s| {
            for writer in 0..4 {
                let (file, go) = (&file, &go);
                s.spawn(move || {
                    go.wait();
                    for _ in 0..300 {
                        append_line(file, Parts(writer)).unwrap();
                    }
                });
            }
        });
        let text = std::fs::read_to_string(&file).unwrap();
        let whole = |l: &str| (0..4).any(|w| l == Parts(w).to_string());
        assert_eq!(
            (
                text.lines().filter(|l| !whole(l)).count(),
                text.lines().count()
            ),
            (0, 1200)
        );
    }
}

//! Discovery files as hints (rule 53). A file that says how to reach a running instance (an endpoint, a token, a pid) is
//! only a hint: it may be left by a process that is gone, and a pid in it may since belong to another process. Only a
//! held lock ([`crate::instance`]) or a live connection proves a process. These helpers keep a hint from being mistaken
//! for proof and from removing someone else's file.
#![cfg_attr(
    not(test),
    deny(
        clippy::let_underscore_must_use,
        clippy::let_underscore_future,
        clippy::let_underscore_untyped
    )
)]

use paddock_env::{There, there};
use std::path::Path;
use std::sync::{Mutex, PoisonError};

/// What a discovery file says about its writer.
pub trait Hint {
    /// The writer's process id.
    fn pid(&self) -> u32;
    /// When the writer started, in milliseconds since the epoch.
    fn started_ms(&self) -> i64;
}

/// The most a hint file may hold; a larger file is not one.
pub const MAX_HINT_BYTES: u64 = 16 * 1024;

/// The bytes of a hint file, `None` when there is no usable one: it is missing, unreadable, not a regular file or larger than
/// [`MAX_HINT_BYTES`]. No hint proves nothing, neither that somebody runs nor that nobody does; a file that is there and cannot be used is
/// named in a warning with the reason. The file is opened once and read through that handle, so what was checked is what is read.
pub fn read_bounded(path: &Path) -> Option<Vec<u8>> {
    match there(read_checked(path)) {
        There::Yes(bytes) => Some(bytes),
        There::No => None,
        There::NotKnown(e) => {
            say_once(format!("{} cannot be used as a hint: {e}", path.display()));
            None
        }
    }
}

/// Whoever waits for a hint asks again and again: the same words are said once, until others come.
fn say_once(what: String) {
    static LAST: Mutex<String> = Mutex::new(String::new());
    let before = {
        let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::replace(&mut *last, what.clone())
    };
    // Said without the lock: a logger may read a hint itself.
    if before != what {
        log::warn!("{what}");
    }
}

fn read_checked(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::{Error, Read};
    let file = std::fs::File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(Error::other("it is no regular file"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_HINT_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_HINT_BYTES {
        return Err(Error::other(format!(
            "it holds more than {MAX_HINT_BYTES} bytes"
        )));
    }
    Ok(bytes)
}

/// Whether the hint was written after a wait began at `since_ms`: a file from before that is an old instance's.
pub fn written_since(hint: &impl Hint, since_ms: i64) -> bool {
    hint.started_ms() >= since_ms
}

/// Whether a hint names a live instance: written after the wait began, or `answers` (a connection was made). A file from
/// before the wait that nothing answers is not the one waited for.
pub fn names_live(hint: &impl Hint, since_ms: i64, answers: impl FnOnce() -> bool) -> bool {
    written_since(hint, since_ms) || answers()
}

/// Removes the file at `path` only if `read` still finds the one that was seen (same pid and same start): a newer
/// instance may have written its own meanwhile, and that one is not removed. Best effort: the check and the removal are
/// two steps, so an instance that writes its file between them loses it; the instance lock
/// ([`crate::instance`]), not this file, is what proves a process, and a lost hint is written again.
pub fn remove_if_same<H: Hint>(path: &Path, seen: &H, read: impl Fn(&Path) -> Option<H>) {
    if read(path).is_some_and(|d| d.pid() == seen.pid() && d.started_ms() == seen.started_ms()) {
        crate::cleanup::remove_file_warn(path);
    }
}

/// Removes the file if it still names this process.
pub fn remove_if_mine<H: Hint>(path: &Path, read: impl Fn(&Path) -> Option<H>) {
    if read(path).is_some_and(|d| d.pid() == std::process::id()) {
        crate::cleanup::remove_file_warn(path);
    }
}

/// Writes `body` to `path` atomically through the shared `paddock_env::write_atomic`: a temporary file beside it with a name no
/// other writer uses, created new (never following a link someone left at that name) and readable by the owner only on Unix,
/// then renamed over `path`. The temporary file is removed when anything fails.
pub fn write_private_atomic(path: &Path, body: &[u8]) -> std::io::Result<()> {
    Ok(paddock_env::write_atomic(path, body, true)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone)]
    struct H(u32, i64);
    impl Hint for H {
        fn pid(&self) -> u32 {
            self.0
        }
        fn started_ms(&self) -> i64 {
            self.1
        }
    }
    fn read(path: &Path) -> Option<H> {
        let t = String::from_utf8(read_bounded(path)?).ok()?;
        let (p, s) = t.split_once(',')?;
        Some(H(p.parse().ok()?, s.parse().ok()?))
    }

    #[test]
    fn a_hint_is_live_only_when_new_or_answered() {
        let old = H(1, 100);
        assert!(written_since(&old, 100));
        assert!(!written_since(&old, 101));
        assert!(names_live(&old, 50, || panic!("not asked: it is new")));
        assert!(!names_live(&old, 200, || false));
        assert!(names_live(&old, 200, || true));
    }

    #[test]
    fn only_the_file_that_was_seen_is_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("agent.json");
        write_private_atomic(&path, b"7,5").unwrap();
        remove_if_same(&path, &H(7, 6), read);
        assert!(path.try_exists().unwrap(), "a newer start is not removed");
        remove_if_same(&path, &H(8, 5), read);
        assert!(path.try_exists().unwrap(), "another pid is not removed");
        remove_if_same(&path, &H(7, 5), read);
        assert!(!path.try_exists().unwrap());
        remove_if_same(&path, &H(7, 5), read);
    }

    #[test]
    fn only_a_file_naming_this_process_is_removed_as_mine() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("agent.json");
        write_private_atomic(&path, format!("{},1", std::process::id() + 1).as_bytes()).unwrap();
        remove_if_mine(&path, read);
        assert!(path.try_exists().unwrap());
        write_private_atomic(&path, format!("{},1", std::process::id()).as_bytes()).unwrap();
        remove_if_mine(&path, read);
        assert!(!path.try_exists().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn a_pipe_is_not_a_hint_and_is_not_waited_on() {
        let tmp = tempfile::tempdir().unwrap();
        let fifo = tmp.path().join("agent.json");
        let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        // SAFETY: mkfifo takes a NUL-terminated path and a mode.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        // Opening a FIFO for reading with no writer would block; the open here is non-blocking only by luck of the check
        // order, so a writer is held open while the read is asked, and the answer is still `None`.
        let _writer = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&fifo)
            .unwrap();
        assert!(read_bounded(&fifo).is_none());
    }

    #[test]
    fn writes_are_atomic_private_and_reads_are_bounded() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("sub").join("f.json");
        write_private_atomic(&path, b"abc").unwrap();
        assert_eq!(read_bounded(&path).unwrap(), b"abc");
        let leftovers = std::fs::read_dir(tmp.path().join("sub"))
            .unwrap()
            .flatten()
            .count();
        assert_eq!(leftovers, 1, "no temporary file is left behind");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        std::fs::write(
            &path,
            vec![0u8; usize::try_from(MAX_HINT_BYTES).unwrap() + 1],
        )
        .unwrap();
        assert!(read_bounded(&path).is_none());
        assert!(read_bounded(&tmp.path().join("missing")).is_none());
        let under_a_file = path.join("x");
        assert!(
            write_private_atomic(&under_a_file, b"x").is_err(),
            "the folder cannot be made under a file"
        );
        // A path that is a folder: the temporary file is written, the rename fails, and the temporary file is removed.
        let folder = tmp.path().join("folder");
        std::fs::create_dir(&folder).unwrap();
        assert!(write_private_atomic(&folder, b"x").is_err());
        assert_eq!(
            std::fs::read_dir(tmp.path()).unwrap().flatten().count(),
            2,
            "only `sub` and `folder` remain"
        );
        assert!(read_bounded(&folder).is_none(), "a folder is not a hint");
    }

    /// Windows has two answers for a folder that is opened as a file, by how its name is written. Only the first is worth a warning: a hint
    /// is a file, so its name never ends with a separator.
    #[cfg(windows)]
    #[test]
    fn a_folder_is_refused_and_one_named_with_a_separator_is_not_found() {
        use std::io::ErrorKind::{NotFound, PermissionDenied};
        let tmp = tempfile::tempdir().unwrap();
        let plain = tmp.path().to_path_buf();
        let named_as_folder = plain.join("");
        assert!(named_as_folder.to_string_lossy().ends_with('\\'));
        let got = [plain, named_as_folder].map(|path| read_checked(&path).unwrap_err());
        assert_eq!(
            got.each_ref().map(std::io::Error::kind),
            [PermissionDenied, NotFound],
            "{got:?}"
        );
    }

    /// Without a word a damaged file reads as "nobody is there".
    #[test]
    fn a_file_that_cannot_be_used_is_named_once_and_a_missing_one_is_not() {
        let tmp = tempfile::tempdir().unwrap();
        crate::testchild::log_lines();
        assert!(read_bounded(&tmp.path().join("missing")).is_none());
        assert_eq!(crate::testchild::log_lines(), Vec::<String>::new());
        for _ in 0..3 {
            assert!(read_bounded(tmp.path()).is_none());
        }
        let said = crate::testchild::log_lines();
        let said: Vec<_> = said.iter().filter(|l| l.contains("as a hint")).collect();
        assert_eq!(said.len(), 1, "{said:?}");
    }
}

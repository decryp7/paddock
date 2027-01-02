//! Atomic file replacement: the new content is written to a temporary file beside the target, flushed to disk, and
//! renamed over it, so a reader (or a crash, or power loss) sees the old file or the new one, never half of one.

use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::{Result, io};
use crate::parts::PART;
use crate::{There, there};

static WRITER: Mutex<()> = Mutex::new(());
static NEXT_TMP: AtomicU64 = AtomicU64::new(0);

/// Points in a write where a test can make it fail (a stand-in for a kill or a full disk).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    /// The temporary file exists and is empty.
    Created,
    /// Half of the bytes are in the temporary file.
    PartlyWritten,
    /// All bytes are flushed; the rename has not happened.
    Written,
}

/// Writes `bytes` to `path` atomically, creating its folder; with `private` the file is owner-only (0600) on Unix, else it keeps the
/// rights of the file it replaces. One write at a time per process. On failure the old file is untouched and the temporary file is
/// removed. A link at `path` is replaced by the file.
pub fn write_atomic(path: &Path, bytes: &[u8], private: bool) -> Result<()> {
    write_hooked(
        path,
        bytes,
        &mut |tmp| create(tmp, Rights::of(path, private)),
        &mut |_, _| Ok(()),
    )
}

/// [`write_atomic`] where the caller creates the temporary file: `create` gets its path (beside the target, not existing
/// yet) and must create it new and open it for writing. `paddock-secrets` uses it on Windows to create the file with an
/// owner-only security descriptor and no sharing, so no other principal can open it at any point. A failed creation fails
/// the write like any other step: nothing is replaced and no temporary file is left.
pub fn write_atomic_created(
    path: &Path,
    bytes: &[u8],
    create: &mut dyn FnMut(&Path) -> std::io::Result<std::fs::File>,
) -> Result<()> {
    write_hooked(path, bytes, create, &mut |_, _| Ok(()))
}

/// [`write_atomic`] for content that comes in pieces, such as an export: `write` puts it into [`NewFile`], which is flushed and
/// renamed over `path` once `write` has returned `Ok`. An error or a panic of `write` (a cancel too) or an error of the flush removes the
/// new file and leaves the old one as it is. Other writes of the process go on meanwhile; only the rename waits for its turn. Until then
/// the disk holds both files, the new one beside `path` under a name that ends in `.part`; one that a kill leaves behind goes at the next
/// start, by the note that it has in `notes` ([`crate::PartNotes`]). The folder must be there: a person chose it, and a mistyped one is not made.
///
/// The new file has the rights of the old one. On Windows it has those that the folder gives to new files; rights that somebody set on the
/// old file alone are not carried over. Where `path` is a link, the file that it leads to is replaced and the link stays.
pub fn write_atomic_with<T, E: From<std::io::Error>>(
    notes: &crate::PartNotes,
    path: &Path,
    write: impl FnOnce(&mut NewFile) -> std::result::Result<T, E>,
) -> std::result::Result<T, E> {
    let target = behind_a_link(path)?;
    let part = part_name(&target);
    let _note = notes.note(&std::path::absolute(&part)?)?;
    // Names the file that was asked for, not the one beside it.
    let file = create(&part, Rights::of(&target, false)).map_err(io("create", &target));
    let file = file.map_err(std::io::Error::from)?;
    let mut made = Made::new(&part);
    let mut new = NewFile {
        out: BufWriter::new(file),
        target: target.clone(),
    };
    let written = write(&mut new)?;
    new.flush()?;
    flush_to_disk(new.out.get_ref()).map_err(|e| kept_the_old(e, &target))?;
    drop(new);
    let _one = WRITER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let renamed = made.rename_to(&target).map_err(io("replace", &target));
    renamed.map_err(std::io::Error::from)?;
    sync_dir(folder_of(&target));
    Ok(written)
}

/// The file that `path` leads to when it is a link, else `path`.
fn behind_a_link(path: &Path) -> std::io::Result<PathBuf> {
    match there(path.symlink_metadata()) {
        There::Yes(found) if found.is_symlink() => crate::winpath::real(path).map_err(|e| {
            let why = format!(
                "{} is a link, and the file behind it can't be reached: {e}",
                path.display()
            );
            std::io::Error::new(e.kind(), why)
        }),
        // Whatever can't be looked at shows when the new file is made beside it.
        _ => Ok(path.to_path_buf()),
    }
}

fn part_name(target: &Path) -> PathBuf {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    // conformance: dropped-error — before 1970 the number beside it still makes the name a new one
    let now = since.map_or(0, |d| d.as_nanos());
    let n = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{now:x}-{n}.{PART}"));
    folder_of(target).join(name)
}

/// A file that this write has made. It is removed unless it took its place, also when a panic ends the write.
struct Made<'a> {
    path: &'a Path,
    in_place: bool,
}

impl<'a> Made<'a> {
    fn new(path: &'a Path) -> Made<'a> {
        Made {
            path,
            in_place: false,
        }
    }

    fn rename_to(&mut self, target: &Path) -> std::io::Result<()> {
        std::fs::rename(self.path, target)?;
        self.in_place = true;
        Ok(())
    }
}

impl Drop for Made<'_> {
    fn drop(&mut self) {
        if !self.in_place {
            remove_left(self.path);
        }
    }
}

/// The new file of [`write_atomic_with`], buffered. It can't be taken for written: whoever lent it flushes it.
#[derive(Debug)]
pub struct NewFile {
    out: BufWriter<std::fs::File>,
    target: PathBuf,
}

impl Write for NewFile {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let written = self.out.write(bytes);
        written.map_err(|e| kept_the_old(e, &self.target))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let flushed = self.out.flush();
        flushed.map_err(|e| kept_the_old(e, &self.target))
    }
}

impl Seek for NewFile {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        let found = self.out.seek(to);
        found.map_err(|e| kept_the_old(e, &self.target))
    }
}

/// On a full disk a person asks first whether the older file is lost, so the error says it. The kind stays.
fn kept_the_old(e: std::io::Error, target: &Path) -> std::io::Error {
    use std::io::ErrorKind::{QuotaExceeded, StorageFull};
    if matches!(e.kind(), StorageFull | QuotaExceeded)
        && matches!(there(target.metadata()), There::Yes(_))
    {
        let why = format!("{e}; the older {} is still there", target.display());
        return std::io::Error::new(e.kind(), why);
    }
    e
}

pub(crate) fn write_hooked(
    path: &Path,
    bytes: &[u8],
    create: &mut dyn FnMut(&Path) -> std::io::Result<std::fs::File>,
    hook: &mut dyn FnMut(Stage, &Path) -> std::io::Result<()>,
) -> Result<()> {
    let _one = WRITER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = folder_of(path);
    std::fs::create_dir_all(dir).map_err(io("create folder", dir))?;
    write_and_rename(&temp_name(dir, path), path, bytes, create, hook)
}

fn folder_of(path: &Path) -> &Path {
    path.parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// Removes a file of ours that nobody needs any more. One that stays is said in the log and in nothing else: it is never read, and the
/// caller's own answer is the one that counts.
pub(crate) fn remove_left(path: &Path) {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            log::warn!("{} is left behind: {e}", path.display());
        }
        _ => {}
    }
}

/// A power cut or a kill between making the file and the rename leaves it behind for good, on purpose: nobody reads it, and
/// finding it would cost every write a look at the folder and a delete.
fn temp_name(dir: &Path, path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    dir.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        NEXT_TMP.fetch_add(1, Ordering::Relaxed)
    ))
}

fn write_and_rename(
    tmp: &Path,
    path: &Path,
    bytes: &[u8],
    create: &mut dyn FnMut(&Path) -> std::io::Result<std::fs::File>,
    hook: &mut dyn FnMut(Stage, &Path) -> std::io::Result<()>,
) -> Result<()> {
    let file = create(tmp).map_err(io("create", tmp))?;
    let mut made = Made::new(tmp);
    // After `made`, so that it is closed first: Windows removes no open file.
    let mut file = file;
    hook(Stage::Created, tmp).map_err(io("prepare", tmp))?;
    let (first, rest) = bytes.split_at(bytes.len() / 2);
    file.write_all(first).map_err(io("write", tmp))?;
    hook(Stage::PartlyWritten, tmp).map_err(io("write", tmp))?;
    file.write_all(rest).map_err(io("write", tmp))?;
    flush_to_disk(&file).map_err(io("flush", tmp))?;
    drop(file);
    hook(Stage::Written, tmp).map_err(io("write", tmp))?;
    made.rename_to(path).map_err(io("replace", path))?;
    sync_dir(folder_of(path));
    Ok(())
}

/// Who may open a new file.
enum Rights {
    /// What the system gives to new files.
    Usual,
    /// Its owner alone.
    #[cfg_attr(not(unix), expect(dead_code, reason = "Windows has no mode"))]
    Owner,
    /// As the file that it replaces.
    #[cfg(unix)]
    Like(std::fs::Permissions),
}

impl Rights {
    #[cfg(unix)]
    fn of(replaced: &Path, private: bool) -> Rights {
        match there(replaced.metadata()) {
            _ if private => Rights::Owner,
            There::Yes(old) => Rights::Like(old.permissions()),
            There::No => Rights::Usual,
            // Too few rights can be seen and repaired, too many can't.
            There::NotKnown(_) => Rights::Owner,
        }
    }

    /// Windows has no mode: a file has the rights of its folder, and the per-user folder is private already.
    #[cfg(not(unix))]
    fn of(_: &Path, _: bool) -> Rights {
        Rights::Usual
    }
}

fn create(path: &Path, rights: Rights) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if !matches!(rights, Rights::Usual) {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    #[cfg(unix)]
    if let Rights::Like(old) = rights
        && let Err(e) = file.set_permissions(old)
    {
        log::warn!("{} stays open to its owner only: {e}", path.display());
    }
    #[cfg(not(unix))]
    let _ = rights;
    Ok(file)
}

/// Waits until the disk has the file.
fn flush_to_disk(file: &std::fs::File) -> std::io::Result<()> {
    flushed(file.sync_all(), || simple_flush(file))
}

/// Some network drives don't know the strong flush that macOS has; the simple one is what they offer then. Every other error counts.
fn flushed(
    strong: std::io::Result<()>,
    simple: impl FnOnce() -> std::io::Result<()>,
) -> std::io::Result<()> {
    match strong {
        Err(e) if not_offered(&e) => {
            log::info!("the drive has no full flush ({e}), so the simple one is used");
            simple()
        }
        other => other,
    }
}

fn not_offered(e: &std::io::Error) -> bool {
    #[cfg(unix)]
    // One number on Linux, two on macOS.
    if e.raw_os_error()
        .is_some_and(|code| [libc::ENOTSUP, libc::EOPNOTSUPP].contains(&code))
    {
        return true;
    }
    e.kind() == std::io::ErrorKind::Unsupported
}

#[cfg(unix)]
#[allow(unsafe_code)]
fn simple_flush(file: &std::fs::File) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: `fsync` takes no pointer, and the descriptor is open for as long as `file` is borrowed.
    match unsafe { libc::fsync(file.as_raw_fd()) } {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

/// Windows has one flush only.
#[cfg(not(unix))]
fn simple_flush(file: &std::fs::File) -> std::io::Result<()> {
    file.sync_all()
}

/// Makes the rename durable where the platform needs it. A folder that can't be flushed (some network file systems refuse it) is no failed
/// write: the new file is complete and in place, and only a power loss right now would bring the old one back, which is complete too.
fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Err(e) = std::fs::File::open(dir).and_then(|d| d.sync_all()) {
        log::debug!("the folder {} could not be flushed: {e}", dir.display());
    }
    #[cfg(not(unix))]
    let _ = dir;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Notes in a folder that no test looks at; a write makes it, and its note is gone afterwards.
    fn notes() -> crate::PartNotes {
        thread_local! {
            static DIR: tempfile::TempDir = tempfile::tempdir().unwrap();
        }
        DIR.with(|dir| crate::PartNotes::in_folder(dir.path()))
    }

    fn leftovers(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .filter(|n| n.ends_with(".tmp") || n.ends_with(PART))
            .collect()
    }

    #[test]
    fn writes_and_replaces_creating_the_folder() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("a/b/state.json");
        write_atomic(&f, b"one", false).unwrap();
        write_atomic(&f, b"two", false).unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"two");
        assert!(leftovers(f.parent().unwrap()).is_empty());
    }

    #[test]
    fn a_failure_before_the_rename_never_shows_a_partial_file() {
        for stage in [Stage::PartlyWritten, Stage::Written] {
            let t = tempfile::tempdir().unwrap();
            let f = t.path().join("state.json");
            write_atomic(&f, b"old content", false).unwrap();
            let mut seen_old = true;
            let r = write_hooked(
                &f,
                b"new content that is longer",
                &mut |t| create(t, Rights::Usual),
                &mut |s, _| {
                    // At the failure point the target is still the complete old file.
                    seen_old &= std::fs::read(&f).unwrap() == b"old content";
                    if s == stage {
                        Err(std::io::Error::other("killed"))
                    } else {
                        Ok(())
                    }
                },
            );
            assert!(r.is_err(), "{stage:?}");
            assert!(seen_old);
            assert_eq!(std::fs::read(&f).unwrap(), b"old content");
            assert!(
                leftovers(t.path()).is_empty(),
                "the temporary file is removed"
            );
        }
    }

    #[test]
    fn a_failure_on_a_new_file_leaves_no_file() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("state.json");
        let r = write_hooked(&f, b"x", &mut |t| create(t, Rights::Usual), &mut |_, _| {
            Err(std::io::Error::other("full"))
        });
        assert!(r.is_err());
        assert!(!f.try_exists().unwrap());
    }

    #[test]
    fn a_folder_in_the_target_place_is_an_error() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("state.json");
        std::fs::create_dir(&f).unwrap();
        let e = write_atomic(&f, b"x", false).unwrap_err();
        assert!(e.to_string().contains("state.json"));
        assert!(leftovers(t.path()).is_empty());
    }

    #[test]
    fn a_file_where_the_folder_should_be_is_an_error() {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(t.path().join("dir"), "x").unwrap();
        assert!(write_atomic(&t.path().join("dir/state.json"), b"x", false).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn private_files_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("secret.json");
        write_atomic(&f, b"x", true).unwrap();
        assert_eq!(
            std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn concurrent_writers_leave_one_complete_file() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("state.json");
        std::thread::scope(|s| {
            for i in 0..8u8 {
                let f = f.clone();
                s.spawn(move || write_atomic(&f, &[b'a' + i; 4096], false).unwrap());
            }
        });
        let got = std::fs::read(&f).unwrap();
        assert_eq!(got.len(), 4096);
        assert!(got.iter().all(|b| *b == got[0]));
        assert!(leftovers(t.path()).is_empty(), "no temporary file is left");
    }

    /// Every writer succeeds when many write the same target and each temporary name is its own (the per-process counter):
    /// two writers that shared `<name>.tmp` lost data twice (Spotter's avatar, the pre-push reuse store).
    #[test]
    fn temporary_names_are_never_shared() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("avatar.png");
        let names: std::collections::HashSet<_> =
            (0..64).map(|_| temp_name(t.path(), &f)).collect();
        assert_eq!(names.len(), 64);
        assert!(names.iter().all(|n| n != &f.with_extension("tmp")));
    }

    /// The caller creates the temporary file (`paddock-secrets` creates it with an owner-only security descriptor and no
    /// sharing on Windows, so no other principal can open it, not even before the value is written).
    #[test]
    fn the_caller_creates_the_temporary_file_beside_the_target() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("admin.key");
        let mut seen = Vec::new();
        write_atomic_created(&f, b"secret", &mut |tmp| {
            seen.push(tmp.to_path_buf());
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(tmp)
        })
        .unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"secret");
        assert_eq!(seen.len(), 1, "once per write");
        assert_eq!(
            seen[0].parent(),
            Some(t.path()),
            "the temporary file is beside the target"
        );
        assert_ne!(seen[0], f);
        // A failed creation replaces nothing and leaves no temporary file.
        let e = write_atomic_created(&f, b"other", &mut |_| Err(std::io::Error::other("no acl")))
            .unwrap_err();
        assert!(e.to_string().contains("no acl"), "{e}");
        assert_eq!(std::fs::read(&f).unwrap(), b"secret");
        assert!(leftovers(t.path()).is_empty());
    }
    #[test]
    fn pieces_replace_the_file_only_when_all_are_written() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("export.csv");
        let pieces = |text: &'static str, end: std::io::Result<u32>| {
            write_atomic_with(&notes(), &f, |new| {
                new.write_all(text.as_bytes())?;
                assert!(std::fs::read(&f).is_ok_and(|old| old == b"old") || text == "old");
                end
            })
        };
        assert_eq!(pieces("old", Ok(7)).unwrap(), 7);
        let e = pieces("half of", Err(std::io::Error::other("cancelled"))).unwrap_err();
        assert_eq!(e.to_string(), "cancelled");
        assert_eq!(std::fs::read(&f).unwrap(), b"old");
        assert!(leftovers(t.path()).is_empty());
        pieces("new", Ok(0)).unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"new");
        assert!(leftovers(t.path()).is_empty());

        let typo = t.path().join("no-such-folder/export.csv");
        let e = write_atomic_with(&notes(), &typo, |_| Ok::<(), std::io::Error>(())).unwrap_err();
        assert!(e.to_string().contains("folder/export.csv"), "{e}");
    }

    /// The last bytes reach the file only with the flush, and nobody but the function can see its error.
    #[test]
    fn a_failed_flush_keeps_the_old_file() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("export.csv");
        write_atomic(&f, b"old", false).unwrap();
        let r: std::io::Result<()> = write_atomic_with(&notes(), &f, |new| {
            new.write_all(b"new")?;
            // A file that is open for reading only takes no byte.
            new.out = BufWriter::new(std::fs::File::open(&f)?);
            new.write_all(b"new")
        });
        assert!(r.is_err());
        assert_eq!(std::fs::read(&f).unwrap(), b"old");
        assert!(leftovers(t.path()).is_empty());
    }

    #[test]
    fn another_file_is_written_while_pieces_still_come() {
        let t = tempfile::tempdir().unwrap();
        let (export, settings) = (t.path().join("export.csv"), t.path().join("settings.json"));
        let r: std::io::Result<()> = write_atomic_with(&notes(), &export, |new| {
            let (done, wait) = std::sync::mpsc::channel();
            let settings = settings.clone();
            // Not joined: with the turn held it would never end.
            std::thread::spawn(move || done.send(write_atomic(&settings, b"x", false).is_ok()));
            assert_eq!(wait.recv_timeout(crate::hang_guard::HANG_GUARD), Ok(true));
            new.write_all(b"x")
        });
        r.unwrap();
        assert_eq!(
            std::fs::read(export).unwrap(),
            std::fs::read(settings).unwrap()
        );
    }

    #[test]
    fn a_full_disk_says_that_the_older_file_is_still_there() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("export.csv");
        let full = || std::io::Error::from(std::io::ErrorKind::StorageFull);
        assert_eq!(kept_the_old(full(), &f).to_string(), full().to_string());
        write_atomic(&f, b"old", false).unwrap();
        let e = kept_the_old(full(), &f);
        assert_eq!(e.kind(), std::io::ErrorKind::StorageFull);
        assert!(e.to_string().ends_with("export.csv is still there"), "{e}");
        let other = kept_the_old(std::io::Error::other("no right"), &f);
        assert_eq!(other.to_string(), "no right");
    }

    #[test]
    fn a_panic_of_the_writer_leaves_only_the_old_file() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("export.csv");
        write_atomic(&f, b"old", false).unwrap();
        let mut beside = Vec::new();
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            write_atomic_with(&notes(), &f, |new| -> std::io::Result<()> {
                new.write_all(b"new")?;
                beside = leftovers(t.path());
                panic!("a fault in the writer")
            })
        }));
        assert!(ended.is_err());
        assert!(
            beside[0].starts_with("export.csv.") && beside[0].ends_with(".part"),
            "a person can see what it is: {beside:?}"
        );
        assert_eq!(std::fs::read(&f).unwrap(), b"old");
        assert_eq!(std::fs::read_dir(t.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_file_that_has_the_name_already_is_not_removed() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("state.json");
        let taken = std::cell::RefCell::new(PathBuf::new());
        let r = write_atomic_created(&f, b"x", &mut |tmp| {
            std::fs::write(tmp, "somebody else's")?;
            taken.replace(tmp.to_path_buf());
            create(tmp, Rights::Usual)
        });
        assert!(r.is_err());
        assert_eq!(
            std::fs::read(taken.into_inner()).unwrap(),
            b"somebody else's"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_new_file_has_the_rights_of_the_old_one_before_its_first_byte() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        for rights in [0o600, 0o640, 0o664] {
            let f = t.path().join("export.csv");
            std::fs::write(&f, "old").unwrap();
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(rights)).unwrap();
            write_atomic_with(&notes(), &f, |new| {
                assert_eq!(mode(&t.path().join(&leftovers(t.path())[0])), rights);
                new.write_all(b"new")
            })
            .unwrap();
            assert_eq!(mode(&f), rights);
            write_atomic(&f, b"newer", false).unwrap();
            assert_eq!(mode(&f), rights);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_stays_and_the_file_behind_it_is_replaced() {
        let t = tempfile::tempdir().unwrap();
        let (real, link) = (t.path().join("real"), t.path().join("export.csv"));
        std::fs::create_dir(&real).unwrap();
        std::fs::write(real.join("data.csv"), "old").unwrap();
        std::os::unix::fs::symlink(real.join("data.csv"), &link).unwrap();
        write_atomic_with(&notes(), &link, |new| new.write_all(b"new")).unwrap();
        assert!(link.symlink_metadata().unwrap().is_symlink());
        assert_eq!(std::fs::read(real.join("data.csv")).unwrap(), b"new");

        std::fs::remove_file(real.join("data.csv")).unwrap();
        let e = write_atomic_with(&notes(), &link, |new| new.write_all(b"new")).unwrap_err();
        assert!(e.to_string().contains("export.csv is a link"), "{e}");
        assert!(link.symlink_metadata().unwrap().is_symlink());
    }

    #[test]
    fn only_a_flush_that_the_drive_has_not_is_done_the_simple_way() {
        let did = |strong: std::io::Result<()>| {
            let mut simple = false;
            let r = flushed(strong, || {
                simple = true;
                Ok(())
            });
            (simple, r.is_ok())
        };
        let none = std::io::ErrorKind::Unsupported;
        assert_eq!(did(Ok(())), (false, true));
        assert_eq!(did(Err(none.into())), (true, true));
        #[cfg(unix)]
        assert_eq!(
            did(Err(std::io::Error::from_raw_os_error(libc::ENOTSUP))),
            (true, true)
        );
        assert_eq!(
            did(Err(std::io::ErrorKind::StorageFull.into())),
            (false, false)
        );
        assert!(flushed(Err(none.into()), || Err(none.into())).is_err());

        let t = tempfile::tempdir().unwrap();
        let file = std::fs::File::create(t.path().join("x")).unwrap();
        simple_flush(&file).unwrap();
    }
}

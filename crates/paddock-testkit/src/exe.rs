//! Programs a test writes and starts: the `ETXTBSY` ("text file busy") rule in one place.
//!
//! A test that writes a program (a script, a copied binary, a changed installed program) and runs it, or runs a program and
//! then rewrites it, can meet Linux's refusal to execute a file that is open for writing and to write a file that is being
//! executed: a child another thread forked in the middle of the write still holds the write handle, and the address space of a
//! process that just ended is released a moment after `wait` returned. The refusal passes by itself, but nothing can be waited
//! on, so [`paddock_env::text_busy`] retries that one error for a bounded time (the cause, the bound and the sources are
//! its module text; CI run 8174 failed `a_program_changed_after_install...` this way once in about 3000 runs).
//!
//! Use [`write_program`] to write a program (it never holds a write handle itself and replaces a program that runs) and
//! [`spawn`], [`output`] and [`status`] to start one the test did not write (a copied binary), in every test, instead of
//! `std::fs::write` plus `Command::spawn`: a test that does the plain thing fails now and then on a loaded Linux machine.

use paddock_env::text_busy::retry;
use std::io;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Output};
use std::sync::atomic::{AtomicU64, Ordering};

/// Writes `bytes` to `path` as a program (mode 0o755 on Unix), replacing what is there, and closes it before returning, so
/// the file is ready to run. It appears whole: until then whoever looks at `path` sees what stood there before.
///
/// On Unix the file is made by a short-lived `install` process from a staging file beside it, never by this process:
///
/// - **no leaked write handle.** The only descriptor that was ever open for writing on the program belongs to a process that has
///   ended when this returns, so a child another thread forks cannot hold it, and the exec of `path` cannot meet `ETXTBSY`
///   for that reason. (The staging file's write handle can leak, which is harmless: the staging file is never run, and is
///   removed.)
/// - **a running program is replaced, not rewritten,** so one that has just ended, or still runs, never makes this fail with
///   `ETXTBSY`. Windows replaces no program that runs: that is an error, and the old program stays.
///
/// # Errors
/// The file could not be written.
pub fn write_program(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> io::Result<()> {
    let bytes = bytes.as_ref();
    appear(path.as_ref(), |beside| {
        #[cfg(not(unix))]
        return std::fs::write(beside, bytes);
        #[cfg(unix)]
        {
            let staging = beside.with_extension("staging");
            let made =
                std::fs::write(&staging, bytes).and_then(|()| install_program(&staging, beside));
            // Also after a write that failed half way; that fault is then the one to tell.
            made.and(std::fs::remove_file(&staging))
        }
    })
}

/// Lets a file appear at `path` whole: `make` writes it under the name it is given, beside `path`, and one rename puts it in place of what
/// stood there. Nothing is left behind when a step fails. For tests: nothing is flushed to the disk, and nothing takes turns.
pub(crate) fn appear(path: &Path, make: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let beside = path.with_file_name(format!(
        ".{name}.{}-{}.new",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let done = make(&beside).and_then(|()| {
        // conformance: write-atomic — a program needs its right to run before it has its name, and a hard link has no bytes to write
        std::fs::rename(&beside, path)
    });
    // It is still there after a failure, and where both names were links of one file: then the rename has nothing to do.
    let left = match std::fs::remove_file(&beside) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };
    done.and(left)
        .map_err(|e| io::Error::new(e.kind(), format!("cannot write {}: {e}", path.display())))
}

#[cfg(unix)]
fn install_program(from: &Path, to: &Path) -> io::Result<()> {
    // The OS tool by its absolute path: a test may have emptied PATH.
    const INSTALL: &str = "/usr/bin/install";
    let out = paddock_env::command::command(INSTALL)
        .args(["-m", "755"])
        .args([from, to])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => io::Error::new(
                e.kind(),
                format!(
                    "{INSTALL} is missing: install it (coreutils) to run tests that write programs"
                ),
            ),
            _ => e,
        })?;
    if !out.status.success() {
        return Err(io::Error::other(format!(
            "install: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(())
}

/// [`Command::spawn`], retrying `ETXTBSY`.
///
/// # Errors
/// The program could not be started.
pub fn spawn(cmd: &mut Command) -> io::Result<Child> {
    let what = format!("start {}", cmd.get_program().to_string_lossy());
    retry(&what, || cmd.spawn())
}

/// [`Command::output`], retrying `ETXTBSY`.
///
/// # Errors
/// The program could not be started.
pub fn output(cmd: &mut Command) -> io::Result<Output> {
    let what = format!("run {}", cmd.get_program().to_string_lossy());
    retry(&what, || cmd.output())
}

/// [`Command::status`], retrying `ETXTBSY`.
///
/// # Errors
/// The program could not be started.
pub fn status(cmd: &mut Command) -> io::Result<ExitStatus> {
    let what = format!("run {}", cmd.get_program().to_string_lossy());
    retry(&what, || cmd.status())
}

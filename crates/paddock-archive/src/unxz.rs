//! Reads what an `.xz` file holds while it is unpacked, so a limit or a cancel ends it before more is written.

use crate::control::Control;
use crate::error::{ArchiveError, Result, io};
use crate::writer::Cap;
use lzma_rust2::XzReader;
use std::cell::RefCell;
use std::io::Read;
use std::path::PathBuf;
use std::rc::Rc;

/// The most memory for one file: a dictionary of 128 MiB and the reader itself. `xz -9` asks for 64 MiB. A file says how much it needs,
/// and could ask for 4 GiB.
const MAX_MEMORY_KIB: u32 = 130 * 1024;

/// Why reading stopped. Whoever reads through other code gets only an `io::Error`, and finds the cause here.
pub(crate) type Stopped = Rc<RefCell<Option<ArchiveError>>>;

/// The content of the `.xz` file that `packed` reads.
pub(crate) struct Unxz<'a, R: Read> {
    from: XzReader<R>,
    archive: PathBuf,
    given: u64,
    cap: Cap,
    ctl: &'a dyn Control,
    stopped: Stopped,
}

impl<'a, R: Read> Unxz<'a, R> {
    pub(crate) fn new(
        packed: R,
        archive: PathBuf,
        cap: Cap,
        ctl: &'a dyn Control,
        stopped: Stopped,
    ) -> Self {
        Unxz {
            from: XzReader::new_mem_limit(packed, false, MAX_MEMORY_KIB),
            archive,
            given: 0,
            cap,
            ctl,
            stopped,
        }
    }

    pub(crate) fn more(&mut self, buf: &mut [u8]) -> Result<usize> {
        self.ctl.check()?;
        if buf.is_empty() {
            return Ok(0);
        }
        let n = self.from.read(buf).map_err(|e| self.fault(e))?;
        if n == 0 {
            // Only one file may lie in it: the rest would be left out without a word.
            return match self.from.inner_mut().read(&mut [0]) {
                Ok(0) => Ok(0),
                Ok(_) => Err(ArchiveError::Corrupt(
                    "something stands behind its end".into(),
                )),
                Err(e) => Err(self.fault(e)),
            };
        }
        self.given = self.given.saturating_add(n as u64);
        if self.given > self.cap.bytes {
            return Err(self.cap.error());
        }
        Ok(n)
    }

    fn fault(&self, e: std::io::Error) -> ArchiveError {
        if e.raw_os_error().is_some() {
            return io("read", &self.archive)(e);
        }
        if e.kind() == std::io::ErrorKind::OutOfMemory {
            return ArchiveError::Unsupported(
                "the archive needs more than 128 MiB of memory to unpack, which is not allowed. Use one that was packed with `xz -9` or less."
                    .into(),
            );
        }
        ArchiveError::Corrupt(e.to_string())
    }
}

impl<R: Read> Read for Unxz<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.more(buf).map_err(|why| {
            let text = why.to_string();
            *self.stopped.borrow_mut() = Some(why);
            std::io::Error::other(text)
        })
    }
}

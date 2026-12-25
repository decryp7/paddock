//! The run log of `run`: the command's stdout and stderr, as they arrive, in `<runs>/<agent>/<start>-<short-name>.log`
//! (ADR 0090's captured tool output, its minimal part). `<runs>` is `<dev-targets>/runs` (docs/dev-setup.md, "Where things live").
//!
//! **Masked.** What the environment calls a secret and well-known token shapes are replaced before a byte is written
//! ([`crate::mask::Secrets`]); [`Keep::Off`] keeps no output at all. **Nothing lost while the disk
//! takes something:** a thread of its own writes the file, from a buffer of [`BUFFER`] bytes. When that is full, the copying of the output waits
//! for the disk, and the command with it, as with `tee`; the run's end says for how long. Only a disk that takes nothing for [`STUCK`], or a
//! run that is being stopped, leaves output out of the file, and the place and the number of bytes are written there.
//!
//! A shared cache (ER-51): **owner** `run` (only it writes or removes these files, and only names of its own shape); **size** no limit
//! (decision 1676 of 2026-12-23); **eviction** [`clean`], once a day: every log not written to for [`MAX_AGE`], whoever wrote it, and
//! the folders left empty. A log whose run still lives is never touched ([`RunLog`] holds it).

mod clean;
mod end;
mod find;
mod names;
#[cfg(test)]
mod testing;
mod writer;

pub use clean::{Cleaned, MAX_AGE, OWN_LOG, clean, clean_own_logs, clean_when_due};
pub use end::{END_TAIL_BYTES, LOG_HEADER, RunEnd, read_end, read_end_of, writes_end_record};
pub use find::{Found, Logs, logs_of, opened_since, run_of, running};
pub use names::{clean_name, is_run_log, record_of};
pub use writer::{BUFFER, Keep, Lost, RunLog, Stream};

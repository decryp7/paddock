//! The writer of the record: a thread of its own, so that a slow or full disk costs the record and never the step's time.

use crate::programs::{Line, Room};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, channel, sync_channel};
use std::time::Duration;

/// Makes the step's file, which must not be there yet: a launcher never writes into the file of another.
pub(super) fn make(path: &Path) -> Result<File, String> {
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(fail)?;
    }
    let mut new = OpenOptions::new();
    new.write(true).create_new(true).open(path).map_err(fail)
}

/// The way to the writer.
pub(super) struct Writer {
    /// Needs no limit of its own: the room bounds what is ever sent.
    lines: Sender<String>,
    room: Room,
    done: Receiver<Result<(), String>>,
}

impl Writer {
    /// Starts the thread that writes into `to`.
    pub fn start(to: File) -> std::io::Result<Writer> {
        let (lines, queue) = channel();
        let (say, done) = sync_channel(1);
        std::thread::Builder::new()
            .name("launch-record".into())
            .spawn(move || {
                // Nobody listens any more when the step did not wait for a slow disk.
                let _ = say.send(write(to, &queue));
            })?;
        Ok(Writer {
            lines,
            room: Room::default(),
            done,
        })
    }

    /// A line for the record, or for its count of those that were left out. Never waits.
    pub fn line(&mut self, line: &Line) {
        let text = line.text();
        if self.room.takes(line, &text) {
            // The writer that has stopped says why at the end.
            let _ = self.lines.send(text);
        }
    }

    /// Counts `n` lines that never became one of the record.
    pub fn lost(&mut self, n: u64) {
        self.room.lost(n);
    }

    /// Takes the file away again: nothing ran, so there is nothing to record.
    pub fn discard(self, path: &Path) {
        drop(self);
        // One that stays is empty, and a reader says so.
        let _ = std::fs::remove_file(path);
    }

    /// The step's last line and the record's. Waits up to `most` for the disk.
    pub fn end(mut self, line: Line, most: Duration) -> Result<(), String> {
        self.line(&line);
        let event = self.room.end();
        self.line(&Line { event, ..line });
        drop(self.lines);
        self.done
            .recv_timeout(most)
            .unwrap_or_else(|_| Err(format!("its disk took longer than {} s", most.as_secs())))
    }
}

/// Writes the lines until no more can come. Stops at the first error.
fn write(mut to: File, queue: &Receiver<String>) -> Result<(), String> {
    for text in queue {
        to.write_all(format!("{text}\n").as_bytes())
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

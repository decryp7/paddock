//! The writer of the record: a thread of its own, so that a slow or full disk costs the record and never the step's time.

use crate::programs::{Line, Room, Share};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel, sync_channel};
use std::time::{Duration, Instant};

/// Makes the step's file, which must not be there yet: a launcher never writes into the file of another.
pub(super) fn make(path: &Path) -> Result<File, String> {
    // The file's name and no folder: the text can end up in the record, which never holds a path.
    let fail = |e: std::io::Error| {
        format!(
            "{}: {e}",
            path.file_name().unwrap_or_default().to_string_lossy()
        )
    };
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(fail)?;
    }
    let mut new = OpenOptions::new();
    new.write(true).create_new(true).open(path).map_err(fail)
}

/// The way to the writer.
pub(super) struct Writer {
    /// Needs no limit of its own: the room bounds what waits in it.
    lines: Sender<(Share, String)>,
    room: Room,
    /// The room of each line that is on the disk.
    written: Receiver<(Share, usize)>,
    done: Receiver<Result<(), String>>,
}

impl Writer {
    /// Starts the thread that writes into `to`.
    pub fn start(to: File) -> std::io::Result<Writer> {
        let (lines, queue) = channel();
        let (say, done) = sync_channel(1);
        let (free, written) = channel();
        std::thread::Builder::new()
            .name("launch-record".into())
            .spawn(move || {
                // Nobody listens any more when the step did not wait for a slow disk.
                paddock_env::nobody_waits(say.send(write(to, &queue, &free)));
            })?;
        Ok(Writer {
            lines,
            room: Room::default(),
            written,
            done,
        })
    }

    /// A line for the record, or for its count of those that were left out. Never waits.
    pub fn line(&mut self, line: &Line) {
        for (share, size) in self.written.try_iter() {
            self.room.written(share, size);
        }
        let text = line.text();
        if self.room.takes(line, &text) {
            // The writer that has stopped says why at the end.
            paddock_env::nobody_waits(self.lines.send((Room::share(line), text)));
        }
    }

    /// A fact: they come all at once when the command has ended, so this waits for the disk, until `until`.
    pub fn fact(&mut self, line: &Line, until: Instant) {
        while !self.room.has_room_for_a_fact()
            // conformance: dropped-error — too late or a writer that has stopped: the room then counts the fact as left out, and the end says why
            && let Ok((share, size)) = self
                .written
                // clock: matter — facts for the record; one that comes later is counted as left out
                .recv_timeout(until.saturating_duration_since(Instant::now()))
        {
            self.room.written(share, size);
        }
        self.line(line);
    }

    /// Counts `n` lines that never became one of the record.
    pub fn lost(&mut self, n: u64) {
        self.room.lost(n);
    }

    /// Takes the file away again: nothing ran, so there is nothing to record.
    pub fn discard(self, path: &Path) {
        drop(self);
        // One that stays is empty, and a reader says so.
        paddock_proc::cleanup::remove_file_warn(path);
    }

    /// Puts the test in the place of the thread that says how the writing went.
    #[cfg(test)]
    pub fn answered_by_another(&mut self) -> std::sync::mpsc::SyncSender<Result<(), String>> {
        let (say, done) = sync_channel(1);
        self.done = done;
        say
    }

    /// The step's last line and the record's. Waits up to `most` for the disk.
    #[cfg(test)]
    pub fn end(mut self, line: Line, most: Duration) -> Result<(), String> {
        self.line(&line);
        self.close(line, most)
    }

    /// The record's last line, at the time and place of `line`. Waits up to `most` for the disk.
    pub fn close(mut self, line: Line, most: Duration) -> Result<(), String> {
        let event = self.room.end();
        self.line(&Line { event, ..line });
        drop(self.lines);
        // clock: matter — the record must not hold the step's end; the answer says that it is late
        self.done.recv_timeout(most).unwrap_or_else(|why| {
            Err(match why {
                RecvTimeoutError::Timeout => super::late("it was not written", most),
                RecvTimeoutError::Disconnected => "the thread that writes it has stopped".into(),
            })
        })
    }
}

/// Writes the lines until no more can come. Stops at the first error.
fn write(
    mut to: File,
    queue: &Receiver<(Share, String)>,
    free: &Sender<(Share, usize)>,
) -> Result<(), String> {
    for (share, text) in queue {
        to.write_all(format!("{text}\n").as_bytes())
            .map_err(|e| e.to_string())?;
        // Nobody asks for room any more once the last line is in.
        paddock_env::nobody_waits(free.send((share, text.len() + 1)));
    }
    Ok(())
}

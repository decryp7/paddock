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
        let (free, written) = channel();
        let done = thread("launch-record", to, queue, free)?;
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
        ended(&self.done, most)
    }
}

/// The way to a small file whose lines nobody counts: a thread of its own writes them. The caller bounds how many can wait.
pub(super) struct Lines {
    lines: Sender<((), String)>,
    done: Receiver<Result<(), String>>,
}

impl Lines {
    /// Starts the thread `name` that writes into `to`.
    pub fn start(to: File, name: &str) -> std::io::Result<Lines> {
        let (lines, queue) = channel();
        // Nobody asks for the room of these.
        let (free, _) = channel();
        let done = thread(name, to, queue, free)?;
        Ok(Lines { lines, done })
    }

    /// Its thread stays in the first line until the reader goes: a pipe that nobody reads is the disk that takes nothing.
    #[cfg(test)]
    pub fn stuck() -> (Lines, std::io::PipeReader) {
        let (to, reader) = held_file();
        let lines = Lines::start(to, "launch-test").unwrap();
        // More than a pipe holds.
        lines.write("x".repeat(1 << 20));
        (lines, reader)
    }

    /// Writes `line` later. Never waits.
    pub fn write(&self, line: String) {
        // The writer that has stopped says why at the end.
        paddock_env::nobody_waits(self.lines.send(((), line)));
    }

    /// Why lines are not on the disk. Waits up to `most` for it.
    pub fn end(self, most: Duration) -> Result<(), String> {
        drop(self.lines);
        ended(&self.done, most)
    }
}

/// A file that takes only a little until somebody reads the other end.
#[cfg(test)]
pub(super) fn held_file() -> (File, std::io::PipeReader) {
    let (reader, writer) = std::io::pipe().unwrap();
    #[cfg(unix)]
    let to = File::from(std::os::fd::OwnedFd::from(writer));
    #[cfg(windows)]
    let to = File::from(std::os::windows::io::OwnedHandle::from(writer));
    (to, reader)
}

/// The thread `name` that writes what comes through `queue` into `to`, and at its end says how that went.
fn thread<S: Copy + Send + 'static>(
    name: &str,
    to: File,
    queue: Receiver<(S, String)>,
    free: Sender<(S, usize)>,
) -> std::io::Result<Receiver<Result<(), String>>> {
    let (say, done) = sync_channel(1);
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            // Nobody listens any more when the step did not wait for a slow disk.
            paddock_env::nobody_waits(say.send(write(to, &queue, &free)));
        })?;
    Ok(done)
}

/// What a writer says at its end, when it says it within `most`.
fn ended(done: &Receiver<Result<(), String>>, most: Duration) -> Result<(), String> {
    // clock: matter — a file must not hold the step's end; the answer says that it is late
    done.recv_timeout(most).unwrap_or_else(|why| {
        Err(match why {
            RecvTimeoutError::Timeout => super::late("it was not written", most),
            RecvTimeoutError::Disconnected => "the thread that writes it has stopped".into(),
        })
    })
}

/// Writes the lines until no more can come. Stops at the first error.
fn write<S: Copy>(
    mut to: File,
    queue: &Receiver<(S, String)>,
    free: &Sender<(S, usize)>,
) -> Result<(), String> {
    for (share, text) in queue {
        to.write_all(format!("{text}\n").as_bytes())
            .map_err(|e| e.to_string())?;
        // Nobody asks for room any more once the last line is in.
        paddock_env::nobody_waits(free.send((share, text.len() + 1)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A disk that takes no byte is a pipe here that nobody reads.
    #[test]
    fn a_file_whose_disk_hangs_holds_up_neither_the_next_line_nor_the_end() {
        let (lines, reader) = Lines::stuck();
        lines.write("the next".into());
        // clock: data — whatever the time, nobody reads before the end has answered
        let most = Duration::from_millis(1);
        let why = lines.end(most).unwrap_err();
        assert!(why.contains("not written within"), "{why}");
        drop(reader);
    }
}

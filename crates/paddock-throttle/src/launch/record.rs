//! The writer of the record: a thread of its own behind a bounded queue, so that a slow or full disk costs lines and never the step's time.

use crate::programs::{Event, Id, Line, MAX_BYTES, Place, Room, before_first_line};
use paddock_env::held_lock::{HeldLock, Mode};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::Duration;

/// The lines that may wait for the disk.
const QUEUE: usize = 1024;

/// The record's file, held by this launcher until the step has ended: steps that run beside each other never write into one record.
pub(super) struct Open {
    file: HeldLock,
    room: Room,
}

#[cfg(all(test, target_os = "linux"))]
impl Open {
    /// An empty record in `file`.
    pub fn of(file: File) -> Open {
        let room = Room::after(0).unwrap_or_else(|| unreachable!("an empty file has room"));
        let file = HeldLock::try_lock(file, Mode::Exclusive);
        let file = file
            .ok()
            .flatten()
            .unwrap_or_else(|| unreachable!("nobody else has it"));
        Open { file, room }
    }
}

/// Opens the record at `path` for one more step of the run `trace`. What another run left there is cleared.
pub(super) fn open(path: &Path, trace: &Id) -> Result<Open, String> {
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(fail)?;
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(fail)?;
    let held = HeldLock::try_lock(file, Mode::Exclusive).map_err(fail)?;
    let held =
        held.ok_or_else(|| format!("{}: another step is written into it", path.display()))?;
    let mut file = held.file();
    let mut old = Vec::new();
    let most = u64::try_from(MAX_BYTES).unwrap_or(u64::MAX);
    file.take(most).read_to_end(&mut old).map_err(fail)?;
    // A line that cannot be read says nothing about its run; the first one that can does.
    let of = old
        .split(|b| *b == b'\n')
        .find_map(|l| Some(Line::parse(l).ok()?.place.trace));
    if of.as_ref() != Some(trace) && !old.is_empty() {
        file.set_len(0).map_err(fail)?;
        old.clear();
    }
    let size = file.seek(SeekFrom::End(0)).map_err(fail)?;
    let room = usize::try_from(size).ok().and_then(Room::after);
    let room = room.ok_or_else(|| format!("{}: it is full", path.display()))?;
    file.write_all(before_first_line(old.last().copied()).as_bytes())
        .map_err(fail)?;
    Ok(Open { file: held, room })
}

/// The way to the writer.
pub(super) struct Writer {
    lines: Option<SyncSender<Line>>,
    dropped: Arc<AtomicU64>,
    done: Receiver<Result<(), String>>,
}

impl Writer {
    /// Starts the thread that writes into `to`.
    pub fn start(to: Open) -> std::io::Result<Writer> {
        let (lines, queue) = sync_channel(QUEUE);
        let (say, done) = sync_channel(1);
        let dropped = Arc::new(AtomicU64::new(0));
        let lost = Arc::clone(&dropped);
        std::thread::Builder::new()
            .name("launch-record".into())
            .spawn(move || {
                // Nobody listens any more when the step did not wait for a slow disk.
                let _ = say.send(write(to, &queue, &lost));
            })?;
        Ok(Writer {
            lines: Some(lines),
            dropped,
            done,
        })
    }

    /// A line for the record. Never waits: with a full queue it is dropped and counted.
    pub fn line(&self, line: Line) {
        let sent = self
            .lines
            .as_ref()
            .is_some_and(|l| l.try_send(line).is_ok());
        if !sent {
            self.drops(1);
        }
    }

    /// Counts `n` lines that could not be taken.
    pub fn drops(&self, n: u64) {
        self.dropped.fetch_add(n, Ordering::SeqCst);
    }

    /// The step's last line. Waits up to `most` for it to be written; the record's own last line follows it.
    pub fn end(mut self, line: Line, most: Duration) -> Result<(), String> {
        let slow = || format!("its disk took longer than {} s", most.as_secs());
        let until = std::time::Instant::now() + most;
        let mut line = Some(line);
        if let Some(lines) = self.lines.take() {
            // The one line that must not be dropped: it waits for a place in the queue.
            while let Some(l) = line.take() {
                match lines.try_send(l) {
                    Ok(()) => {}
                    Err(std::sync::mpsc::TrySendError::Full(l)) => {
                        if std::time::Instant::now() >= until {
                            return Err(slow());
                        }
                        line = Some(l);
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    // The writer has stopped and says why below.
                    Err(std::sync::mpsc::TrySendError::Disconnected(_)) => break,
                }
            }
        }
        let left = until.saturating_duration_since(std::time::Instant::now());
        self.done.recv_timeout(left).unwrap_or_else(|_| Err(slow()))
    }
}

/// Writes the lines until the step's end. Stops at the first error: a record that goes on after a gap would look whole.
fn write(to: Open, queue: &Receiver<Line>, dropped: &AtomicU64) -> Result<(), String> {
    let Open { file, mut room } = to;
    let mut lines = 0;
    for line in queue {
        let text = line.text();
        if !room.takes(&line.event, &text) {
            dropped.fetch_add(1, Ordering::SeqCst);
            continue;
        }
        put(file.file(), &text)?;
        lines += 1;
        if matches!(line.event, Event::StepEnd(_)) {
            let end = Line {
                at: line.at,
                place: Place { ..line.place },
                event: Event::RecordEnd {
                    lines,
                    dropped: dropped.load(Ordering::SeqCst),
                },
            };
            return put(file.file(), &end.text());
        }
    }
    Err("the step's end never came".into())
}

fn put(mut file: &File, text: &str) -> Result<(), String> {
    file.write_all(format!("{text}\n").as_bytes())
        .map_err(|e| e.to_string())
}

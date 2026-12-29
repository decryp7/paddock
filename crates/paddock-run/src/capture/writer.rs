//! Writes the output of a command into its log, from a thread of its own.

use super::end::{LOG_HEADER, RunEnd};
use super::find::RUN_LINE;
use crate::mask::{Secrets, StreamMask};
use crate::safe::{LogName, Safe};
#[cfg(unix)]
use paddock_env::held_lock::{HeldLock, Mode};
use std::collections::VecDeque;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The most output that waits for the writer (memory, not a limit of the log): a command that writes 50 MB at once is not held up, however
/// slow the disk is. Measured: docs/benchmarks.md, "Masking and writing of the run log".
pub const BUFFER: usize = 64 << 20;

/// How long a command, and the end of a run, wait for a disk that takes nothing.
const STUCK: Duration = Duration::from_secs(10);

/// How long the end of a run that was stopped waits for the disk at all.
const AFTER_STOP: Duration = Duration::from_secs(2);

/// What a run log keeps of the command's output.
#[derive(Debug, Clone)]
pub enum Keep {
    /// All of it, with these values masked.
    Masked(Secrets),
    /// None of it (`--no-copy`): the log says so and holds the run's id, `run`'s own lines and the end.
    Off,
}

/// Which of the command's streams a piece came from: each is masked on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    /// Standard output.
    Out,
    /// Standard error.
    Err,
}

/// What the log could not take.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lost {
    /// Bytes of output that are not in the log.
    pub bytes: u64,
    /// The disk's first error, or that it took nothing for too long.
    pub why: Option<String>,
}

/// One piece on its way to the file.
#[derive(Debug)]
enum Piece {
    Output(Stream, Vec<u8>),
    /// That many bytes were left out here.
    Gap(Stream, u64),
    /// A line of `run`'s own.
    Line(String),
    /// The last piece, with `run`'s last lines.
    End(String),
}

/// What a piece costs in the buffer beside its bytes, so that many small ones do not fill the memory unseen.
const PIECE: usize = 64;

#[derive(Debug, Default)]
struct Queue {
    pieces: VecDeque<Piece>,
    /// Bytes that are not on the disk yet.
    waiting: usize,
    /// Goes up with every write, so that a waiter tells a slow disk from one that is stuck.
    written: u64,
    /// The last piece is in: nothing more is taken.
    ended: bool,
    /// The writer has left.
    done: bool,
    lost: Lost,
    /// How many of the command's streams wait for room now, since when, and for how long before that.
    holds: u32,
    /// How often a stream has begun to wait.
    #[cfg(test)]
    waits: u32,
    since: Option<Instant>,
    held: Duration,
    /// The value of `written` at which a stream gave up waiting: none waits again before the disk has taken something.
    gave_up: Option<u64>,
    /// When the run was stopped: nothing waits any more.
    let_go: Option<Instant>,
    /// How often the end of the log has waited for the writer.
    #[cfg(test)]
    ends: u32,
}

impl Queue {
    /// Whether a stream has to wait before it adds a piece of `bytes`.
    fn is_full_for(&self, bytes: usize) -> bool {
        self.waiting + bytes + PIECE > BUFFER
            && !(self.let_go.is_some() || self.ended || self.gave_up == Some(self.written))
    }

    fn held(&self) -> Duration {
        // clock: data — how long the streams were held: only ever read as a lower bound, which load lengthens
        self.held + self.since.map_or(Duration::ZERO, |s| s.elapsed())
    }
}

#[derive(Debug, Default)]
struct Shared {
    queue: Mutex<Queue>,
    moved: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn add(&self, piece: Piece) {
        self.put(&mut self.lock(), piece);
    }

    /// Adds output, once there is room for it; gives up on a disk that takes nothing for `stuck`.
    fn add_output(&self, from: Stream, bytes: Vec<u8>, stuck: Duration) {
        let mut q = self.lock();
        if q.is_full_for(bytes.len()) {
            q.holds += 1;
            #[cfg(test)]
            {
                q.waits += 1;
            }
            q.since.get_or_insert_with(Instant::now);
            let mut patience = Patience::new(q.written, Instant::now(), stuck);
            while q.is_full_for(bytes.len()) {
                // conformance: dropped-error — it says that the disk took nothing for too long, and `gave_up` keeps that
                let Ok(left) = patience.left(q.written, Instant::now(), None) else {
                    q.gave_up = Some(q.written);
                    self.moved.notify_all();
                    break;
                };
                let (next, _) = self
                    .moved
                    // clock: matter — the writer's patience, which starts again with every line written
                    .wait_timeout(q, left)
                    .unwrap_or_else(PoisonError::into_inner);
                q = next;
            }
            q.holds -= 1;
            if q.holds == 0 {
                q.held = q.held();
                q.since = None;
            }
        }
        self.put(&mut q, Piece::Output(from, bytes));
    }

    fn put(&self, q: &mut Queue, piece: Piece) {
        if q.ended {
            return;
        }
        match piece {
            Piece::Output(from, bytes) if q.waiting + bytes.len() + PIECE > BUFFER => {
                let n = bytes.len() as u64;
                q.lost.bytes += n;
                // At most one gap for each stream stands at the end, however long the disk takes.
                let same = q.pieces.iter_mut().rev().take(2).find_map(|p| match p {
                    Piece::Gap(of, lost) if *of == from => Some(lost),
                    _ => None,
                });
                match same {
                    Some(lost) => *lost += n,
                    None => q.pieces.push_back(Piece::Gap(from, n)),
                }
            }
            piece => {
                q.waiting += match &piece {
                    Piece::Output(_, b) => b.len() + PIECE,
                    _ => 0,
                };
                q.ended = matches!(piece, Piece::End(_));
                q.pieces.push_back(piece);
            }
        }
        self.moved.notify_all();
    }

    #[cfg(test)]
    fn with_a_full_buffer(&self, add: impl FnOnce()) {
        self.lock().waiting += BUFFER;
        add();
        self.lock().waiting -= BUFFER;
    }

    /// The writer: masks what comes and writes it until [`Piece::End`]. After an error it goes on counting, so nothing ever waits for it.
    /// The file is closed before `done` is said: who waits for that may ask at once whether somebody still writes the log.
    fn write_all(&self, to: impl Write, secrets: &Secrets) {
        let mut to = Some(to);
        let mut masks = [StreamMask::default(), StreamMask::default()];
        loop {
            let pieces = {
                let mut q = self.lock();
                while q.pieces.is_empty() {
                    q = self.moved.wait(q).unwrap_or_else(PoisonError::into_inner);
                }
                std::mem::take(&mut q.pieces)
            };
            for piece in pieces {
                let (mut out, mut free, mut last) = (Vec::new(), 0, false);
                let mut with_a_gap = 0;
                match piece {
                    Piece::Output(from, bytes) => {
                        free = bytes.len() + PIECE;
                        with_a_gap = masks[from as usize].feed(secrets, &bytes, &mut out);
                    }
                    Piece::Gap(from, lost) => with_a_gap = masks[from as usize].gap(lost),
                    Piece::Line(line) => out = format!("{line}\n").into_bytes(),
                    Piece::End(lines) => {
                        masks.iter_mut().for_each(|m| m.rest(secrets, &mut out));
                        out.extend_from_slice(lines.as_bytes());
                        last = true;
                    }
                }
                let failed = self.lock().lost.why.is_some();
                let result = match &mut to {
                    Some(to) if !failed => to.write_all(&out),
                    _ => Ok(()),
                };
                if last {
                    to = None;
                }
                let mut q = self.lock();
                q.waiting -= free;
                q.written += 1;
                q.done = last;
                q.lost.bytes += with_a_gap;
                if failed || result.is_err() {
                    q.lost.bytes += out.len() as u64;
                }
                if let Err(e) = result {
                    q.lost.why = Some(e.to_string());
                }
                self.moved.notify_all();
                if last {
                    return;
                }
            }
        }
    }

    /// Waits until the writer has left; gives up on a disk that takes nothing for `stuck`, and after a stop on a slow one too.
    fn finished(&self, stuck: Duration) -> Lost {
        let begun = Instant::now();
        let mut q = self.lock();
        let mut patience = Patience::new(q.written, begun, stuck);
        while !q.done {
            #[cfg(test)]
            {
                q.ends += 1;
            }
            // The stop may come while this waits.
            let stopped = q.let_go.map(|stop| stop.max(begun));
            match patience.left(q.written, Instant::now(), stopped) {
                Ok(left) => {
                    let (next, _) = self
                        .moved
                        // clock: matter — the writer's patience, which starts again with every line written
                        .wait_timeout(q, left)
                        .unwrap_or_else(PoisonError::into_inner);
                    q = next;
                }
                Err(why) => {
                    return Lost {
                        bytes: q.lost.bytes + q.waiting as u64,
                        why: Some(q.lost.why.clone().unwrap_or(why)),
                    };
                }
            }
        }
        q.lost.clone()
    }
}

/// How long somebody still waits for a disk. Only the clock decides: a wait can come back a little before its time (Windows), which says nothing
/// about which of the two limits is over.
struct Patience {
    /// What the disk had taken at the last look, and when that was new.
    written: u64,
    moved: Instant,
    stuck: Duration,
}

impl Patience {
    /// For a disk that has taken `written` pieces `now` and is given up when it takes nothing for `stuck`.
    fn new(written: u64, now: Instant, stuck: Duration) -> Patience {
        Patience {
            written,
            moved: now,
            stuck,
        }
    }

    /// How long to wait until the next look, or why not: `written` is what the disk has taken by `now`, and since `stopped` it has a moment only.
    fn left(
        &mut self,
        written: u64,
        now: Instant,
        stopped: Option<Instant>,
    ) -> Result<Duration, String> {
        if written != self.written {
            (self.written, self.moved) = (written, now);
        }
        let left = |from: Instant, limit: Duration| {
            limit
                .checked_sub(now.saturating_duration_since(from))
                .filter(|left| !left.is_zero())
        };
        let after_stop = match stopped {
            Some(stop) => left(stop, AFTER_STOP)
                .ok_or_else(|| "the disk had not taken it 2 s after the stop".to_string())?,
            None => Duration::MAX,
        };
        left(self.moved, self.stuck)
            .map(|l| l.min(after_stop))
            .ok_or_else(|| format!("the disk took nothing for {} s", self.stuck.as_secs()))
    }
}

/// An open run log. Shared by the output pumps, which wait here while the disk is behind ([`RunLog::write`]).
#[derive(Debug)]
pub struct RunLog {
    path: PathBuf,
    copy: bool,
    shared: Arc<Shared>,
}

impl RunLog {
    /// Creates `<runs>/<agent>/<stamp>-<short>.log` (a new file; `-2` ... `-9` when the name is taken) of the run `id`.
    pub fn create(
        id: &str,
        runs: &Path,
        agent: &LogName,
        stamp: &str,
        short: &LogName,
        keep: Keep,
    ) -> std::io::Result<RunLog> {
        let (mut file, path) = open_new(&runs.join(agent.as_str()), stamp, short.as_str())?;
        // The log's own first two lines, there before any output. An id is one line.
        let id = id.lines().next().unwrap_or("");
        writeln!(file, "{LOG_HEADER}\n{RUN_LINE}{id}")?;
        let (copy, secrets) = match keep {
            Keep::Masked(secrets) => (true, secrets),
            Keep::Off => {
                writeln!(file, "[run: the output is not kept (--no-copy)]")?;
                (false, Secrets::default())
            }
        };
        RunLog::over(path, copy, file, secrets)
    }

    /// The log at `path`, written to `file`.
    pub(crate) fn over(
        path: PathBuf,
        copy: bool,
        file: impl Write + Send + 'static,
        secrets: Secrets,
    ) -> std::io::Result<RunLog> {
        let shared = Arc::new(Shared::default());
        let writer = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("run-log".into())
            .spawn(move || writer.write_all(file, &secrets))?;
        Ok(RunLog { path, copy, shared })
    }

    /// The file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Who started the command: the name of the log's folder.
    pub fn agent(&self) -> String {
        let folder = self.path.parent().and_then(Path::file_name);
        folder.map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    }

    /// Appends output of one stream. While the buffer is full it waits for the disk; what a stuck disk leaves over is left out and counted.
    pub fn write(&self, from: Stream, bytes: &[u8]) {
        if self.copy && !bytes.is_empty() {
            self.shared.add_output(from, bytes.to_vec(), STUCK);
        }
    }

    /// Whether the command's output waits for the disk now: the command may stand still because of us.
    pub fn holds(&self) -> bool {
        self.shared.lock().holds > 0
    }

    /// For how long the output has waited for the disk so far.
    pub fn held(&self) -> Duration {
        self.shared.lock().held()
    }

    /// Why the log has not got all of the output, as far as that is seen by now: what still waits for the disk can fail later, and then only
    /// [`RunLog::finish`] says so.
    pub fn cut(&self) -> Option<String> {
        let q = self.shared.lock();
        let given_up = || {
            (q.lost.bytes > 0).then(|| {
                format!(
                    "{} bytes did not fit into the memory while the disk was slow",
                    q.lost.bytes
                )
            })
        };
        q.lost.why.clone().or_else(given_up)
    }

    /// The run is being stopped, or its disk has kept it waiting already: no output waits for the disk from now on, and [`RunLog::finish`] waits only for
    /// a moment.
    pub fn let_go(&self) {
        self.shared.lock().let_go.get_or_insert_with(Instant::now);
        self.shared.moved.notify_all();
    }

    /// Appends a line of `run`'s own.
    pub fn note(&self, line: &Safe) {
        self.shared.add(Piece::Line(line.to_string()));
    }

    /// Ends the log: what is still held, `summary` when there is one, and the run's one final record ([`RunEnd`], user decision 422) as the last
    /// line. Waits for the disk while it goes on taking something, and says what the log could not take.
    pub fn finish(&self, summary: &Safe, end: &RunEnd) -> Lost {
        let summary = if summary.as_str().is_empty() {
            String::new()
        } else {
            format!("{summary}\n")
        };
        self.shared
            .add(Piece::End(format!("{summary}{}\n", end.record(&self.path))));
        self.shared.finished(STUCK)
    }
}

impl Drop for RunLog {
    /// One that was not finished keeps what came, without an end record.
    fn drop(&mut self) {
        if self.shared.lock().ended {
            return;
        }
        self.shared.add(Piece::End(String::new()));
        self.shared.finished(STUCK);
    }
}

/// The writer's file, held as long as it is open so that [`clean`] leaves it alone.
#[cfg(unix)]
struct Open(HeldLock);

#[cfg(not(unix))]
struct Open(File);

impl Open {
    #[cfg(unix)]
    fn new(path: &Path) -> std::io::Result<Open> {
        let file = File::options().write(true).create_new(true).open(path)?;
        // Waits for no longer than a look at it takes ([`running`]).
        HeldLock::lock(file, Mode::Exclusive).map(Open)
    }

    #[cfg(not(unix))]
    fn new(path: &Path) -> std::io::Result<Open> {
        use std::os::windows::fs::OpenOptionsExt;
        /// FILE_SHARE_READ and FILE_SHARE_WRITE, without FILE_SHARE_DELETE.
        const READ_AND_WRITE: u32 = 3;
        let mut new = File::options();
        new.write(true).create_new(true).share_mode(READ_AND_WRITE);
        new.open(path).map(Open)
    }

    fn file(&self) -> &File {
        #[cfg(unix)]
        return self.0.file();
        #[cfg(not(unix))]
        return &self.0;
    }
}

impl Write for Open {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.file().write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.file().flush()
    }
}

/// A new log in `dir`, which is made when it is not there; a clean-up may take the empty folder away in between, so that is tried again.
fn open_new(dir: &Path, stamp: &str, short: &str) -> std::io::Result<(Open, PathBuf)> {
    let mut last = std::io::Error::other("no free run log name");
    let mut n = 1;
    for _ in 0..20 {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(match n {
            1 => format!("{stamp}-{short}.log"),
            n => format!("{stamp}-{short}-{n}.log"),
        });
        match Open::new(&path) {
            Ok(file) => return Ok((file, path)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                n += 1;
                last = e;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => last = e,
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::testing::end;

    #[test]
    fn a_log_holds_the_whole_output_masked_and_ends_with_its_record() {
        let d = tempfile::tempdir().unwrap();
        let value = ["quiet", "Harbour", "72"].concat();
        let secrets = Secrets::of([("NAS_PASSWORD".to_string(), value.clone())]);
        let stamp = "20261125T072833.123Z";
        let make =
            |copy| RunLog::create("r-1", d.path(), &"A".into(), stamp, &"sh".into(), copy).unwrap();
        let log = make(Keep::Masked(secrets));
        let other = make(Keep::Off);
        assert!(other.path().to_string_lossy().ends_with("-sh-2.log"));
        let (a, b) = value.split_at(5);
        for log in [&log, &other] {
            log.write(Stream::Out, format!("one {a}").as_bytes());
            // The other stream in between: each is masked on its own.
            log.write(Stream::Err, b"err\n");
            log.write(Stream::Out, format!("{b} two\nno line break").as_bytes());
            assert_eq!(
                log.finish(&"run: the summary".into(), &end()),
                Lost::default()
            );
            // A helper that is left behind holds the pipe and goes on talking: the record stays the last line.
            log.write(Stream::Out, b"late\n");
            log.note(&"late".into());
        }
        let text = |log: &RunLog| std::fs::read_to_string(log.path()).unwrap();
        let record = |log: &RunLog| end().record(log.path());
        assert_eq!(
            text(&log),
            format!(
                "{LOG_HEADER}\n{RUN_LINE}r-1\nerr\none *** two\nno line break\nrun: the summary\n{}\n",
                record(&log)
            )
        );
        assert_eq!(
            text(&other),
            format!(
                "{LOG_HEADER}\n{RUN_LINE}r-1\n[run: the output is not kept (--no-copy)]\nrun: the summary\n{}\n",
                record(&other)
            )
        );
    }

    /// A disk that takes nothing until it is let go.
    struct Disk {
        to: Arc<Mutex<Vec<u8>>>,
        go: std::sync::mpsc::Receiver<()>,
        fails: bool,
    }

    impl Write for Disk {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let _ = self.go.recv();
            if self.fails {
                return Err(std::io::Error::other("the disk is full"));
            }
            self.to.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// 50 MB in the pieces a pipe gives, while the disk takes nothing at all: the command is not held up.
    #[test]
    fn fifty_megabytes_at_once_wait_for_the_disk_and_not_the_command() {
        let shared = Shared::default();
        let piece = vec![b'y'; 8 * 1024];
        for _ in 0..50_000_000 / piece.len() + 1 {
            shared.add_output(Stream::Out, piece.clone(), Duration::ZERO);
        }
        let q = shared.lock();
        assert_eq!((&q.lost, q.held()), (&Lost::default(), Duration::ZERO));
    }

    /// A writer to a disk of its own, and the two streams of a command that say three times what the buffer holds. Gives what is on the
    /// disk, what the log says it lost and how long the streams were held. `meanwhile` can ask whether they have said everything.
    fn much_output(
        fails: bool,
        // clock: data — the bound the caller chose, handed on
        stuck: Duration,
        meanwhile: impl FnOnce(&Shared, &dyn Fn() -> bool, std::sync::mpsc::Sender<()>),
    ) -> (String, Lost, (Duration, u32), u64) {
        let shared = Arc::new(Shared::default());
        let to = Arc::new(Mutex::new(Vec::new()));
        let (go, wait) = std::sync::mpsc::channel();
        let disk = Disk {
            to: Arc::clone(&to),
            go: wait,
            fails,
        };
        let writer = Arc::clone(&shared);
        let writer = std::thread::spawn(move || writer.write_all(disk, &Secrets::default()));
        let line = [&[b'x'; 65_535][..], b"\n"].concat();
        let lines = 3 * BUFFER / 2 / line.len();
        let streams = [Stream::Out, Stream::Err].map(|from| {
            let (shared, line) = (Arc::clone(&shared), line.clone());
            std::thread::spawn(move || {
                for _ in 0..lines {
                    // clock: data — the bound the caller chose, handed on
                    shared.add_output(from, line.clone(), stuck);
                    assert!(shared.lock().waiting <= BUFFER);
                }
            })
        });
        let all_said = || streams.iter().all(|s| s.is_finished());
        meanwhile(&shared, &all_said, go);
        streams.into_iter().for_each(|s| s.join().unwrap());
        shared.add(Piece::End("the end\n".into()));
        let lost = shared.finished(STUCK);
        writer.join().unwrap();
        let text = String::from_utf8(to.lock().unwrap().clone()).unwrap();
        let held = shared.lock().held();
        let waits = shared.lock().waits;
        (text, lost, (held, waits), (2 * lines * line.len()) as u64)
    }

    fn until_held(shared: &Shared) {
        paddock_testkit::wait::wait_until("a stream waits for the disk", || {
            shared.lock().holds > 0
        });
    }

    /// Both streams wait, neither for the other, and the disk gets every byte.
    #[test]
    fn a_disk_that_is_behind_holds_the_output_and_loses_none() {
        let (text, lost, held, all) = much_output(false, STUCK, |shared, _, go| {
            until_held(shared);
            // From here on it takes everything.
            drop(go);
        });
        let kept: usize = text
            .lines()
            .filter(|l| l.starts_with('x'))
            .map(|l| l.len() + 1)
            .sum();
        assert_eq!((kept as u64, lost), (all, Lost::default()));
        assert!(held.0 > Duration::ZERO && text.ends_with("x\nthe end\n"));
    }

    /// A disk that takes nothing holds the output once, for as long as a stuck one may, and what is left out is said where it is.
    #[test]
    fn a_disk_that_stands_still_costs_the_log_and_not_the_command() {
        for fails in [false, true] {
            let stuck = Duration::from_millis(50);
            // clock: expires — a disk that takes nothing
            let (text, lost, held, all) = much_output(fails, stuck, |shared, all_said, go| {
                // To the last line: one that comes when the disk takes again may rightly wait again.
                paddock_testkit::wait::wait_until("the streams have given up", all_said);
                // clock: expires — a disk that takes nothing
                let end = shared.finished(Duration::from_millis(1));
                assert!(end.why.is_some_and(|w| w.contains("took nothing")));
                drop(go);
            });
            let (held, waits) = held;
            assert!(held >= stuck, "{held:?}");
            // Each of the two streams waits for the disk once and no more: a line after the one that gave up is left out at once.
            assert!(
                (1..=2).contains(&waits),
                "{waits} waits for a disk that took nothing"
            );
            if fails {
                assert_eq!(lost.why.as_deref(), Some("the disk is full"));
                assert!(lost.bytes >= all && text.is_empty(), "{lost:?}");
                continue;
            }
            let kept: usize = text
                .lines()
                .filter(|l| l.starts_with('x'))
                .map(|l| l.len() + 1)
                .sum();
            assert_eq!((kept as u64 + lost.bytes, lost.why), (all, None));
            let said: u64 = text
                .lines()
                .filter_map(|l| {
                    let n = l.strip_prefix("[run: ")?.split(' ').next()?;
                    n.parse::<u64>().ok()
                })
                .sum();
            assert_eq!(said, lost.bytes, "each gap is said where it is");
            assert!(text.ends_with("the end\n"));
        }
    }

    /// What goes with a gap, the line it cut in two, counts in the sum of the run as it does in the log.
    #[test]
    fn the_sum_counts_what_the_marker_in_the_log_counts() {
        let shared = Shared::default();
        let say = |text: &str| shared.add(Piece::Output(Stream::Out, text.into()));
        say("whole\nbegin");
        shared.with_a_full_buffer(|| say("0123456789"));
        say("rest\nwhole again\n");
        shared.add(Piece::End(String::new()));
        let mut to = Vec::new();
        shared.write_all(&mut to, &Secrets::default());
        let text = String::from_utf8(to).unwrap();
        let (before, after) = text
            .split_once("[run: 20 bytes of output are missing here")
            .unwrap();
        assert!(
            before == "whole\n" && after.ends_with("]\nwhole again\n"),
            "{text}"
        );
        assert_eq!(
            shared.lock().lost,
            Lost {
                bytes: 20,
                why: None
            }
        );
    }

    /// A stop frees both streams at once, however long a stuck disk may take otherwise, and the end waits no longer than a moment.
    #[test]
    fn a_stop_lets_go_of_the_output_and_of_the_end() {
        let never = Duration::from_secs(50);
        // clock: absence — a stream waits out a stuck disk although the run is stopped
        let (_, lost, ..) = much_output(false, never, |shared, _, go| {
            until_held(shared);
            shared.lock().let_go = Some(Instant::now());
            shared.moved.notify_all();
            paddock_testkit::wait::wait_until("the streams go on", || shared.lock().holds == 0);
            // clock: absence — the end waits out a stuck disk although the run is stopped
            let end = shared.finished(never);
            assert!(
                end.why
                    .is_some_and(|w| w.contains("had not taken it 2 s after the stop"))
            );
            drop(go);
        });
        assert!(lost.bytes > 0);
    }

    #[test]
    fn the_end_waits_until_one_of_its_limits_is_over_and_names_that_one() {
        let begun = Instant::now();
        // clock: data — a moment of the table, nothing waits
        let at = |micros: u64| begun + Duration::from_micros(micros);
        let stop = u64::try_from(AFTER_STOP.as_micros()).unwrap();
        // clock: data — a moment of the table, nothing waits
        let stuck = Duration::from_micros(5 * stop);
        // clock: data — a moment of the table, nothing waits
        let micros = |n: u64| Ok(Duration::from_micros(n));
        let stopped = || Err("the disk had not taken it 2 s after the stop".to_string());
        let took_nothing = || Err("the disk took nothing for 10 s".to_string());
        // The looks at a disk (when, and how much it had taken), when the run was stopped, and the answer to the last look.
        type Row<'a> = (&'a [(u64, u64)], Option<u64>, Result<Duration, String>);
        let rows: &[Row] = &[
            (&[(0, 0)], None, micros(5 * stop)),
            (&[(5 * stop - 1, 0)], None, micros(1)),
            (&[(5 * stop, 0)], None, took_nothing()),
            // The disk goes on now and then, for longer than a stuck one is waited for: it is not stuck.
            (
                &[(4 * stop, 1), (8 * stop, 2), (9 * stop, 2)],
                None,
                micros(4 * stop),
            ),
            (&[(4 * stop, 1), (9 * stop, 1)], None, took_nothing()),
            // A wait that came back just before the stop's time says neither that the disk is stuck nor that the time is over.
            (&[(stop - 1, 0)], Some(0), micros(1)),
            (&[(stop, 0)], Some(0), stopped()),
            (&[(stop, 1)], Some(0), stopped()),
            // A stop doesn't lengthen the wait for a disk that is stuck already.
            (&[(5 * stop - 1, 0)], Some(5 * stop - 1), micros(1)),
            (&[(5 * stop, 0)], Some(5 * stop - 1), took_nothing()),
        ];
        for (looks, stop_at, expected) in rows {
            // clock: data — a moment of the table, nothing waits
            let mut patience = Patience::new(0, begun, stuck);
            let mut last = None;
            for (now, written) in *looks {
                last = Some(patience.left(*written, at(*now), stop_at.map(at)));
            }
            assert_eq!(
                last.as_ref(),
                Some(expected),
                "{looks:?}, stopped {stop_at:?}"
            );
        }
    }

    /// The stop comes while the end already waits for a disk that is only slow.
    #[test]
    fn a_stop_that_comes_while_the_end_waits_ends_that_wait() {
        let shared = Arc::new(Shared::default());
        let beside = Arc::clone(&shared);
        let stop = std::thread::spawn(move || {
            paddock_testkit::wait::wait_until("the end waits", || beside.lock().ends > 0);
            beside.lock().let_go = Some(Instant::now());
            // The disk goes on, and does not come to the end before the test's own.
            // clock: data — the test's own end
            let until = Instant::now() + Duration::from_secs(50);
            while beside.lock().let_go.is_some() {
                let mut q = beside.lock();
                q.written += 1;
                q.done = Instant::now() > until;
                beside.moved.notify_all();
            }
        });
        // clock: absence — the end waits for the slow disk although the run is stopped
        let end = shared.finished(Duration::from_secs(60));
        shared.lock().let_go = None;
        stop.join().unwrap();
        let why = end.why.unwrap();
        assert!(why.contains("had not taken it 2 s after the stop"), "{why}");
    }

    /// A disk that is too slow for too long costs output without any error of its own, and that is told as well.
    #[test]
    fn output_that_was_left_out_is_told_before_the_end() {
        let (go, wait) = std::sync::mpsc::channel();
        let disk = Disk {
            to: Arc::default(),
            go: wait,
            fails: false,
        };
        let log = RunLog::over("x".into(), true, disk, Secrets::default()).unwrap();
        log.let_go();
        log.write(Stream::Out, &vec![b'a'; BUFFER / 2]);
        assert_eq!(log.cut(), None, "there is room for it");
        log.write(Stream::Out, &vec![b'a'; BUFFER / 2]);
        let why = log.cut().unwrap();
        let bytes = BUFFER / 2;
        assert!(
            why.starts_with(&format!("{bytes} bytes did not fit")),
            "{why}"
        );
        drop(go);
    }

    /// The end of a stuck log is waited for once: what is let go of the log afterwards waits no second time.
    #[test]
    fn a_log_that_was_given_up_is_not_waited_for_again() {
        let (go, wait) = std::sync::mpsc::channel();
        let disk = Disk {
            to: Arc::default(),
            go: wait,
            fails: false,
        };
        let log = RunLog::over("x".into(), true, disk, Secrets::default()).unwrap();
        log.let_go();
        let lost = log.finish(&Safe::default(), &end());
        assert!(lost.why.is_some(), "the control: it was given up");
        let shared = Arc::clone(&log.shared);
        let waits = shared.lock().ends;
        drop(log);
        assert_eq!(shared.lock().ends, waits);
        drop(go);
    }

    /// A log's file that notes, as it is closed, whether the writer had said before that it is done.
    struct Closing {
        shared: Arc<Shared>,
        said_before: Arc<Mutex<Option<bool>>>,
    }

    impl Write for Closing {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Drop for Closing {
        fn drop(&mut self) {
            *self.said_before.lock().unwrap() = Some(self.shared.lock().done);
        }
    }

    /// Whoever waits for the end may look at once whether the log is still written ([`running`]), so its file is closed by then (run 11831:
    /// a command that was over still showed as running).
    #[test]
    fn the_file_is_closed_before_the_writer_says_that_it_is_done() {
        let shared = Arc::new(Shared::default());
        let said_before = Arc::new(Mutex::new(None));
        let file = Closing {
            shared: Arc::clone(&shared),
            said_before: Arc::clone(&said_before),
        };
        shared.add(Piece::End(String::new()));
        shared.write_all(file, &Secrets::default());
        assert_eq!(*said_before.lock().unwrap(), Some(false));
        assert!(shared.lock().done);
    }
}

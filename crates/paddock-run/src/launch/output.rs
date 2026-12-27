//! What a step prints: passed on to where it belongs ([`Target`]), counted, and waited for at the end.
//!
//! The rule for the end: **a time limit runs only while nothing is left to read or to write.** While this process still writes, its own
//! reader is slow, and the step waits for it as the command itself would.

use super::builds::{Builds, Watched};
use super::{By, Stop, TURN};
use std::fs::File;
use std::io::{ErrorKind, PipeReader, PipeWriter, Read, Write};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// Output that may still come after the command's end is waited for this long at a time, and [`LAST_OUTPUT`] in all: a helper that keeps
/// the pipe open does not hold the step, and one that ends just after the command (`cmd > >(tee log)`) still prints its last lines. That is
/// why the wait does not end with the command's own output, which a mark written into the pipe behind it would show.
///
/// Known gap: between a finished read and the mark that a write has begun, a pump thread that gets no processor for this long looks quiet,
/// and what it still holds is lost. No order of the marks closes it.
const QUIET_OUTPUT: Duration = Duration::from_millis(500);
const LAST_OUTPUT: Duration = Duration::from_secs(10);
/// More than a pipe of the usual size and its reader hold. What comes after so much was not the command's: it had ended before. Exception: on
/// Linux a program with `CAP_SYS_RESOURCE`, or a system with a raised `pipe-max-size`, can make the pipe larger; then a helper that prints
/// without a pause can push the command's last lines behind this many bytes.
const MOST_HELD: u64 = 2 << 20;

/// Where a step's output goes. Steps that run at the same time each have their own.
pub trait Target: Send + Sync {
    /// A piece of the step's output. An error: nobody reads it any more, so the step's pipe closes.
    ///
    /// # Errors
    ///
    /// When the output is closed.
    fn out(&self, piece: &[u8]) -> std::io::Result<()>;
    /// The same for its errors.
    ///
    /// # Errors
    ///
    /// When they are closed.
    fn err(&self, piece: &[u8]) -> std::io::Result<()>;
    /// Whether both end in one place: then they share a pipe, so that their order stays.
    fn one_place(&self) -> bool;
    /// For how long the target itself made the step wait so far (a log on a slow disk). It is no time of the step.
    fn held(&self) -> Duration {
        Duration::ZERO
    }
    /// The step is being ended: nothing of it is worth a wait any more.
    fn let_go(&self) {}
    /// Why a piece is lost although [`Target::out`] or [`Target::err`] did not say so: a target that writes to two places goes on with one.
    fn cut(&self) -> Option<String> {
        None
    }
}

/// What each line of the launcher begins with.
const PREFIX: &str = "launcher: ";
/// How the line begins that says that the command could not be started.
pub(super) const CANNOT_RUN: &str = "cannot run `";
/// How the line ends that says that the launcher ended the step because it hung.
pub(super) const ENDED: &str = "; the step is ended with everything it started";

/// Whether `line` is the launcher's and says why the step has no good end: its command could not be started, or it hung and was ended. Its other
/// lines are about what a step left, printed or needed.
pub fn is_reason(line: &str) -> bool {
    line.strip_prefix(PREFIX)
        .is_some_and(|said| said.starts_with(CANNOT_RUN) || said.ends_with(ENDED))
}

/// One line of the launcher's own in this process's errors. Where nobody reads it any more it is dropped.
pub fn say(what: &str) {
    say_to(&Own, what);
}

/// [`say`], beside a step's output.
pub(super) fn say_to(target: &dyn Target, what: &str) {
    #[expect(
        clippy::let_underscore_must_use,
        reason = "the errors are the only place for a line of the launcher; where they are closed, nobody listens any more"
    )]
    let _ = target.err(format!("{PREFIX}{what}\n").as_bytes());
}

/// This process's own output and errors.
pub struct Own;

impl Target for Own {
    fn out(&self, piece: &[u8]) -> std::io::Result<()> {
        let mut out = std::io::stdout().lock();
        out.write_all(piece)?;
        out.flush()
    }
    fn err(&self, piece: &[u8]) -> std::io::Result<()> {
        std::io::stderr().lock().write_all(piece)
    }
    fn one_place(&self) -> bool {
        one_place()
    }
}

/// A file of the step's own. A write that fails costs the log and not the step, and the first fault is kept ([`LogFile::fault`]).
pub struct LogFile(Mutex<(File, Option<std::io::Error>)>);

impl LogFile {
    /// Writes to `file` from where it stands.
    pub fn new(file: File) -> LogFile {
        LogFile(Mutex::new((file, None)))
    }

    fn write(&self, piece: &[u8]) -> std::io::Result<()> {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (file, fault) = &mut *held;
        if fault.is_none() {
            *fault = file.write_all(piece).err();
        }
        Ok(())
    }

    /// Why the log ends before the step did.
    pub fn fault(&self) -> Option<String> {
        let held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        held.1.as_ref().map(ToString::to_string)
    }
}

impl Target for LogFile {
    fn out(&self, piece: &[u8]) -> std::io::Result<()> {
        self.write(piece)
    }
    fn err(&self, piece: &[u8]) -> std::io::Result<()> {
        self.write(piece)
    }
    fn one_place(&self) -> bool {
        true
    }
    fn cut(&self) -> Option<String> {
        self.fault()
    }
}

/// The pipes between the step and its target: one when both streams go to the same place, so that their order stays.
struct Pipes {
    out: (PipeReader, PipeWriter),
    err: Option<(PipeReader, PipeWriter)>,
}

impl Pipes {
    fn make(one_place: bool) -> std::io::Result<Pipes> {
        Ok(Pipes {
            out: std::io::pipe()?,
            err: if one_place {
                None
            } else {
                Some(std::io::pipe()?)
            },
        })
    }
}

/// The ends the step writes to.
pub(super) struct Ends {
    out: PipeWriter,
    err: Option<PipeWriter>,
}

impl Ends {
    /// Gives them to `command`. They close with it, so nothing here keeps a pipe open.
    pub fn give(self, command: &mut Command) {
        match self.err.map(Ok).unwrap_or_else(|| self.out.try_clone()) {
            Ok(err) => command.stderr(err),
            Err(why) => {
                say_to(
                    &Own,
                    &format!("the errors of this step are not in its log, only here: {why}"),
                );
                command.stderr(std::process::Stdio::inherit())
            }
        };
        command.stdout(self.out);
    }
}

/// Whether this process's output and errors go to the same file, pipe or terminal.
#[cfg(unix)]
fn one_place() -> bool {
    use std::os::fd::AsFd;
    use std::os::unix::fs::MetadataExt;
    let of = |fd: std::os::fd::BorrowedFd<'_>| {
        // conformance: dropped-error — not known counts as two places: the step's output and errors then go two ways, as they do by default
        let file = std::fs::File::from(fd.try_clone_to_owned().ok()?);
        // conformance: dropped-error — as above
        let m = file.metadata().ok()?;
        Some((m.dev(), m.ino()))
    };
    let (out, err) = (std::io::stdout(), std::io::stderr());
    of(out.as_fd()).is_some_and(|o| Some(o) == of(err.as_fd()))
}

/// See the Unix version.
#[cfg(windows)]
fn one_place() -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::CompareObjectHandles;
    let (out, err) = (std::io::stdout(), std::io::stderr());
    // SAFETY: two handles of this process that are open as long as it runs.
    unsafe { CompareObjectHandles(out.as_raw_handle(), err.as_raw_handle()) != 0 }
}

/// Work for a thread of its own.
type Job = Box<dyn FnOnce() + Send>;

/// One stream on its way.
#[derive(Default)]
struct Stream {
    /// Passed on so far.
    bytes: AtomicU64,
    /// A piece has been read and is not written yet.
    writing: AtomicBool,
    /// No more comes: the pipe is closed, or nobody reads what is passed on.
    over: AtomicBool,
    /// Why the rest of it is not where it should be.
    cut: OnceLock<String>,
}

/// Why a piece of the output is lost; `None` when its reader has closed, which is his own choice.
pub(crate) fn cut_by(e: &std::io::Error) -> Option<String> {
    (e.kind() != ErrorKind::BrokenPipe).then(|| e.to_string())
}

impl Stream {
    /// Passes on what `from` gives. When the target is closed, `from` closes with it, and the command learns of it at its next
    /// line, as if it wrote there itself.
    fn pump(&self, mut from: impl Read, mut write: impl FnMut(&[u8]) -> std::io::Result<()>) {
        let mut buf = [0u8; 8192];
        loop {
            let piece = match from.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => &buf[..n],
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => {
                    if let Some(why) = cut_by(&e) {
                        self.cut.get_or_init(|| why);
                    }
                    break;
                }
            };
            self.writing.store(true, Ordering::SeqCst);
            let written = write(piece);
            // Counted before it stops writing, so that nobody sees it idle with a piece that is not counted.
            self.bytes.fetch_add(piece.len() as u64, Ordering::SeqCst);
            self.writing.store(false, Ordering::SeqCst);
            if let Err(e) = written {
                if let Some(why) = cut_by(&e) {
                    self.cut.get_or_init(|| why);
                }
                break;
            }
        }
        drop(from);
        self.over.store(true, Ordering::SeqCst);
    }
}

/// What the step printed.
pub(super) struct Output {
    streams: Vec<Arc<Stream>>,
    pub builds: Arc<Builds>,
    /// Where it goes, and the launcher's own lines.
    pub target: Arc<dyn Target>,
}

impl Output {
    /// Makes the pipes and the threads that pass them on: before the command starts, so that a machine without room for them costs the
    /// record and not the step.
    pub fn start(target: &Arc<dyn Target>) -> std::io::Result<(Output, Ends)> {
        Output::start_on(target, &mut |job| {
            let thread = std::thread::Builder::new().name("launch-output".into());
            // Not waited for: a helper may hold the pipe for longer than the step lives ([`Output::drain`]).
            thread.spawn(job).map(drop)
        })
    }

    fn start_on(
        target: &Arc<dyn Target>,
        thread: &mut dyn FnMut(Job) -> std::io::Result<()>,
    ) -> std::io::Result<(Output, Ends)> {
        let Pipes { out, err } = Pipes::make(target.one_place())?;
        let builds = Arc::<Builds>::default();
        let mut streams = Vec::new();
        let mut pump = |from, write: fn(&dyn Target, &[u8]) -> std::io::Result<()>| {
            let stream = Arc::<Stream>::default();
            streams.push(Arc::clone(&stream));
            let from = Watched::new(from, &builds);
            let target = Arc::clone(target);
            thread(Box::new(move || {
                stream.pump(from, |piece| write(&*target, piece));
            }))
        };
        pump(out.0, |t, piece| t.out(piece))?;
        let err = match err {
            Some((from, to)) => {
                pump(from, |t, piece| t.err(piece))?;
                Some(to)
            }
            None => None,
        };
        let target = Arc::clone(target);
        let output = Output {
            streams,
            builds,
            target,
        };
        Ok((output, Ends { out: out.1, err }))
    }

    /// Whether a piece waits for its reader now: the step may stand still because of us.
    pub fn is_writing(&self) -> bool {
        let of = |s: &Arc<Stream>| s.writing.load(Ordering::SeqCst);
        self.streams.iter().any(of)
    }

    /// Why a part of the output is not where it should be, although its reader was there: a full disk behind `> file`. The command's own
    /// result says nothing of it.
    pub fn cut(&self) -> Option<String> {
        let of = |s: &Arc<Stream>| s.cut.get().cloned();
        self.streams
            .iter()
            .find_map(of)
            .or_else(|| self.target.cut())
    }

    /// Whether somebody can still write into a pipe, or a piece of it is still on its way: after [`Output::drain`] the end of the output
    /// may be missing.
    pub fn is_held_open(&self) -> bool {
        let of = |s: &Arc<Stream>| !s.over.load(Ordering::SeqCst);
        self.streams.iter().any(of)
    }

    /// The bytes passed on so far.
    pub fn bytes(&self) -> u64 {
        let of = |s: &Arc<Stream>| s.bytes.load(Ordering::SeqCst);
        self.streams.iter().map(of).sum()
    }

    /// Waits for the rest of the output after the command's end. A stop ends the wait and is noted in `by`; a step that was stopped before
    /// waits [`LAST_OUTPUT`] at most, whatever its reader does. Returns whether all of the command's output is through; when it is not, a line
    /// the caller prints itself (`ci run` does) waits for the same reader.
    pub fn drain(&self, by: &mut By, stop: Stop<'_>) -> bool {
        let (begun, stopped) = (Instant::now(), *by != By::Itself);
        let mut rests: Vec<Rest> = self
            .streams
            .iter()
            .map(|s| Rest::new(s.bytes.load(Ordering::SeqCst)))
            .collect();
        let mut turned = Instant::now();
        loop {
            // A machine that slept, or had no time for this thread, had none for the others.
            let passed = turned.elapsed().min(TURN * 4);
            turned = Instant::now();
            let mut done = true;
            for (rest, stream) in rests.iter_mut().zip(&self.streams) {
                done &= rest.is_done(&Now {
                    passed,
                    over: stream.over.load(Ordering::SeqCst),
                    writing: stream.writing.load(Ordering::SeqCst),
                    bytes: stream.bytes.load(Ordering::SeqCst),
                });
            }
            if done {
                return true;
            }
            // A step that was stopped waits for [`LAST_OUTPUT`] at most: a stop heard again here is most often the same one, passed on by a parent.
            if let Some(signal) = stop().filter(|_| !stopped) {
                *by = By::Stop(signal);
                return false;
            }
            // clock: matter — a person has stopped the step and waits
            if stopped && begun.elapsed() >= LAST_OUTPUT {
                return false;
            }
            std::thread::sleep(TURN);
        }
    }
}

/// A stream as a turn of [`Output::drain`] finds it.
struct Now {
    /// Since the turn before.
    passed: Duration,
    over: bool,
    writing: bool,
    bytes: u64,
}

/// The rest of one stream after the command's end.
struct Rest {
    /// Passed on when the command ended.
    first: u64,
    seen: u64,
    /// Neither read nor written: since the last piece, and in all.
    quiet: Duration,
    idle: Duration,
    done: bool,
}

impl Rest {
    fn new(bytes: u64) -> Rest {
        Rest {
            first: bytes,
            seen: bytes,
            quiet: Duration::ZERO,
            idle: Duration::ZERO,
            done: false,
        }
    }

    /// Whether everything the command wrote is through.
    fn is_done(&mut self, now: &Now) -> bool {
        if now.bytes != self.seen || now.writing {
            self.seen = now.bytes;
            self.quiet = Duration::ZERO;
        } else {
            self.quiet += now.passed;
            self.idle += now.passed;
        }
        self.done |= now.over
            || self.quiet >= QUIET_OUTPUT
            || self.idle >= LAST_OUTPUT
            || now.bytes - self.first > MOST_HELD;
        self.done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the launcher wrote into its errors.
    #[derive(Default)]
    struct Heard(std::sync::Mutex<Vec<u8>>);

    impl Target for Heard {
        fn one_place(&self) -> bool {
            true
        }
        fn out(&self, _: &[u8]) -> std::io::Result<()> {
            Ok(())
        }
        fn err(&self, piece: &[u8]) -> std::io::Result<()> {
            self.0.lock().unwrap().extend_from_slice(piece);
            Ok(())
        }
    }

    /// A reader of a log takes these two for the error of the step, and no other line of the launcher.
    #[test]
    fn the_launchers_reasons_are_known_as_it_writes_them() {
        use crate::launch::{Finding, no_start};
        use crate::programs::Judged;
        let hung = Finding {
            what: Ok(Judged::Silence),
            after: std::time::Duration::from_secs(900),
        };
        let (_, start) = no_start("../dev", &std::io::ErrorKind::NotFound.into());
        for (what, reason) in [
            (start, true),
            (hung.text(true), true),
            (hung.text(false), false),
            ("the step left 1 that is ended: ? (6906)".into(), false),
        ] {
            let heard = Heard::default();
            say_to(&heard, &what);
            let line = String::from_utf8(heard.0.into_inner().unwrap()).unwrap();
            assert_eq!(is_reason(line.trim_end()), reason, "{line}");
            assert!(!is_reason(&what), "who wrote it is part of it: {what}");
        }
    }

    /// A step that was stopped hears the same stop again, passed on by a parent: what is left of its output still comes through.
    #[test]
    fn a_stop_that_comes_again_does_not_cut_the_last_output() {
        let stream = Arc::new(Stream {
            bytes: AtomicU64::new(0),
            writing: AtomicBool::new(true),
            over: AtomicBool::new(false),
            cut: OnceLock::new(),
        });
        let output = Output {
            streams: vec![Arc::clone(&stream)],
            builds: Arc::default(),
            target: Arc::new(Own),
        };
        let mut by = By::Stop(15);
        let through = output.drain(&mut by, &mut || {
            // Everything is written by the time the wait looks again.
            stream.over.store(true, Ordering::SeqCst);
            Some(15)
        });
        assert!(through);
    }

    /// A stop ends the wait for a stream that never ends, at the first time it is asked.
    #[test]
    fn a_stop_ends_the_wait_for_output_at_once() {
        let stream = Arc::new(Stream {
            bytes: AtomicU64::new(0),
            writing: AtomicBool::new(true),
            over: AtomicBool::new(false),
            cut: OnceLock::new(),
        });
        let output = Output {
            streams: vec![stream],
            builds: Arc::default(),
            target: Arc::new(Own),
        };
        let (mut by, mut asked) = (By::Itself, 0);
        let through = output.drain(&mut by, &mut || {
            asked += 1;
            assert_eq!(asked, 1, "the wait went on after a stop");
            Some(15)
        });
        assert!(!through && matches!(by, By::Stop(15)));
    }

    /// The turn, counted from 1, at which the rest of a stream is done; `now` says what each turn finds.
    fn done_at(now: impl Fn(u64) -> (bool, bool, u64)) -> Option<u64> {
        let mut rest = Rest::new(100);
        (1..100_000).find(|turn| {
            let (over, writing, bytes) = now(*turn);
            rest.is_done(&Now {
                passed: Duration::from_millis(10),
                over,
                writing,
                bytes,
            })
        })
    }

    #[test]
    fn the_time_for_the_last_output_runs_only_while_nothing_is_written() {
        assert_eq!(done_at(|t| (t == 3, false, 100)), Some(3), "closed");
        assert_eq!(done_at(|_| (false, false, 100)), Some(50), "held open");
        assert_eq!(done_at(|_| (false, true, 100)), None, "a stopped reader");
        assert_eq!(
            done_at(|t| (false, t <= 5_000, 100)),
            Some(5_050),
            "a reader that goes on after 50 s"
        );
        // A helper that prints on: what the command wrote came before it.
        assert_eq!(
            done_at(|t| (false, false, 100 + t / 20)),
            Some(1_052),
            "10 s in which nothing came"
        );
        assert_eq!(
            done_at(|t| (false, true, 100 + t * 8192)),
            Some(257),
            "more than the pipe held"
        );
    }

    /// Without room for a thread nothing has started yet, and what had begun ends.
    #[test]
    fn a_thread_that_cannot_be_made_is_an_error_before_the_command_starts() {
        for room in [0, 1] {
            let mut threads = Vec::new();
            let own: Arc<dyn Target> = Arc::new(Own);
            let made = Output::start_on(&own, &mut |job| {
                if threads.len() == room {
                    return Err(ErrorKind::OutOfMemory.into());
                }
                threads.push(std::thread::spawn(job));
                Ok(())
            });
            if room == 1 && one_place() {
                assert!(made.is_ok(), "one stream needs one thread");
            } else {
                assert!(made.is_err());
            }
            drop(made);
            for t in threads {
                t.join().unwrap();
            }
        }
    }
}

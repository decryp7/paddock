//! The history of how long each row ran, by which a caller knows what a step usually takes.
//!
//! One writer, this crate. One file, `history.tsv`, in the state folder: a line per finished run,
//! `<epoch seconds>\t<milliseconds>\t<row key>`. Bounded (ER-51): at most [`KEEP_PER_ROW`] lines per row and [`MAX_LINES`] in all; a write
//! drops the oldest lines first. A row's key is the caller's name for it plus its workspace (`DEVKIT_RUN_ROW`, for example
//! `clippy apps/shop`), never the run's own name, which differs every run. The file is a hint: a writer that loses a race loses a
//! line, and a missing file means "no history", which never makes a row quick (ER-33). One that is there and cannot be read is an error for
//! who asks, and is never written anew.

use crate::safe::Safe;
use paddock_env::{There, there};
use std::fs;
use std::path::{Path, PathBuf};

/// The history's file name in the state folder.
pub const FILE: &str = "history.tsv";
/// The file name of [`History::of_memory`].
pub const MEMORY_FILE: &str = "memory.tsv";
/// Its name in an earlier state folder.
pub const EARLIER_FILE: &str = "heavy-history.tsv";
/// Most lines kept in all; the oldest go first.
pub const MAX_LINES: usize = 512;
/// Most lines kept for one row, so a busy row cannot push the others out.
pub const KEEP_PER_ROW: usize = 5;
/// Most recent lines a row's expected time is taken from: its slowest, so a row that is sometimes slow (a cold build) is not quick.
pub const SAMPLES: usize = 3;
/// Longest row key kept, in bytes.
pub const KEY_MAX: usize = 160;
/// Largest file read, in bytes: a bigger one is not ours (or was damaged) and is not read.
const READ_MAX: u64 = 256 * 1024;

/// The history of one state folder.
#[derive(Debug, Clone)]
pub struct History {
    path: PathBuf,
    /// The files of earlier folders. An older tree may still write there, so a line that is only there is added with every record.
    earlier: Vec<PathBuf>,
}

/// One line of the file: epoch seconds, milliseconds, the row key.
pub type Line = (u64, u64, String);

/// The lines that stay (the pure core of [`History::record`], oldest first): per row the newest [`KEEP_PER_ROW`], then overall the newest
/// [`MAX_LINES`]. `lines` is in file order, oldest first.
pub fn trimmed(lines: Vec<Line>) -> Vec<Line> {
    let mut seen: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    let mut keep = vec![true; lines.len()];
    for (i, l) in lines.iter().enumerate().rev() {
        let n = seen.entry(l.2.as_str()).or_insert(0);
        *n += 1;
        if *n > KEEP_PER_ROW {
            keep[i] = false;
        }
    }
    let mut kept: Vec<Line> = lines
        .into_iter()
        .zip(keep)
        .filter_map(|(l, k)| k.then_some(l))
        .collect();
    if kept.len() > MAX_LINES {
        kept.drain(..kept.len() - MAX_LINES);
    }
    kept
}

/// A key made safe for one line of the file: no tab or line break, bounded.
pub fn clean_key(key: &str) -> String {
    let mut out: String = key
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut end = out.len().min(KEY_MAX);
    while !out.is_char_boundary(end) {
        end -= 1;
    }
    out.truncate(end);
    out.trim().to_string()
}

impl History {
    /// The history in the state folder `root`.
    pub fn new(root: &Path) -> History {
        History {
            path: root.join(FILE),
            earlier: Vec::new(),
        }
    }

    /// The history of a run's state folder, which goes on from the ones in its earlier folders.
    pub fn of(cfg: &crate::config::Config) -> History {
        History {
            path: cfg.root.join(FILE),
            earlier: cfg.earlier.iter().map(|e| e.join(EARLIER_FILE)).collect(),
        }
    }

    /// What the last good runs of each step needed of the memory, in bytes: the same file format, the bytes in the place of the
    /// milliseconds. Only a recorded run knows it.
    pub fn of_memory(root: &Path) -> History {
        History {
            path: root.join(MEMORY_FILE),
            earlier: Vec::new(),
        }
    }

    /// The file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Every line, oldest first: the file's own, and those of the earlier files that it does not have.
    fn read(&self) -> std::io::Result<Vec<Line>> {
        let (lines, unread) = self.with_earlier(Self::read_file(&self.path)?);
        unread.map(|()| lines)
    }

    /// `lines` of the file with those of the earlier files, and the first of these that is there and cannot be read.
    fn with_earlier(&self, mut lines: Vec<Line>) -> (Vec<Line>, std::io::Result<()>) {
        let mut unread = Ok(());
        for file in &self.earlier {
            let mut there: std::collections::HashSet<Line> = lines.iter().cloned().collect();
            match Self::read_file(file) {
                Ok(more) => lines.extend(more.into_iter().filter(|l| there.insert(l.clone()))),
                Err(why) => {
                    let why = format!(
                        "the earlier history {} cannot be read: {why}",
                        file.display()
                    );
                    unread = unread.and(Err(std::io::Error::other(why)));
                }
            }
        }
        if !self.earlier.is_empty() {
            lines.sort_by_key(|l| l.0);
        }
        (lines, unread)
    }

    /// The lines of one file; none of one that is not there.
    fn read_file(path: &Path) -> std::io::Result<Vec<Line>> {
        let len = match there(fs::metadata(path)) {
            There::Yes(meta) => meta.len(),
            There::No => return Ok(Vec::new()),
            There::NotKnown(why) => return Err(why),
        };
        if len > READ_MAX {
            return Err(std::io::Error::other(format!(
                "{} holds {len} bytes, more than a history can: it is damaged or not ours. Next: remove it",
                path.display()
            )));
        }
        let text = fs::read_to_string(path)?;
        // skip-ok: a statistical sample (the slowest of the last runs); a torn line from two appenders only thins it, and no history falls back.
        let lines = text
            .lines()
            .filter_map(|l| {
                let mut it = l.splitn(3, '\t');
                let epoch = it.next()?.parse().ok()?;
                let ms = it.next()?.parse().ok()?;
                let key = it.next()?.to_string();
                (!key.is_empty()).then_some((epoch, ms, key))
            })
            .collect();
        Ok(lines)
    }

    /// How long the row usually runs, in seconds: the slowest of its last [`SAMPLES`] runs; `None` when it has no history.
    ///
    /// # Errors
    ///
    /// When the file or an earlier one is there and cannot be read.
    pub fn expected_secs(&self, key: &str) -> std::io::Result<Option<f64>> {
        Ok(self.highest(key)?.map(|ms| ms as f64 / 1000.0))
    }

    /// The highest value of the last [`SAMPLES`] runs of `key`.
    ///
    /// # Errors
    ///
    /// When the file or an earlier one is there and cannot be read.
    pub fn highest(&self, key: &str) -> std::io::Result<Option<u64>> {
        let key = clean_key(key);
        if key.is_empty() {
            return Ok(None);
        }
        let rows: Vec<u64> = self
            .read()?
            .into_iter()
            .filter(|r| r.2 == key)
            .map(|r| r.1)
            .collect();
        let last = &rows[rows.len().saturating_sub(SAMPLES)..];
        Ok(last.iter().max().copied())
    }

    /// Adds a finished run and trims the file (oldest first). Err: the file could not be written, or is there and could not be read, and is as it
    /// was; or an earlier file could not be read, then the run was added and the lines of that file come with a later record. The run is not
    /// affected.
    pub fn record(&self, key: &Safe, secs: f64, epoch: u64) -> std::io::Result<()> {
        if !secs.is_finite() || secs < 0.0 {
            return Ok(());
        }
        self.add(key.as_str(), (secs * 1000.0).round() as u64, epoch)
    }

    /// [`History::record`] of any value.
    pub fn add(&self, key: &str, value: u64, epoch: u64) -> std::io::Result<()> {
        let key = clean_key(key);
        if key.is_empty() {
            return Ok(());
        }
        let (mut lines, unread) = self.with_earlier(Self::read_file(&self.path)?);
        lines.push((epoch, value, key));
        let kept = trimmed(lines);
        let body: String = kept
            .iter()
            .map(|(e, ms, k)| format!("{e}\t{ms}\t{k}\n"))
            .collect();
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        paddock_env::write_atomic(&self.path, body.as_bytes(), false)?;
        unread.map_err(|why| std::io::Error::other(format!("this run is in it, but {why}")))
    }

    /// Lines in the file now.
    ///
    /// # Errors
    ///
    /// When the file or an earlier one is there and cannot be read.
    pub fn len(&self) -> std::io::Result<usize> {
        Ok(self.read()?.len())
    }

    /// Whether the file holds no line.
    ///
    /// # Errors
    ///
    /// When the file or an earlier one is there and cannot be read.
    pub fn is_empty(&self) -> std::io::Result<bool> {
        Ok(self.len()? == 0)
    }
}

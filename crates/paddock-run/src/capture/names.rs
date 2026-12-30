//! How the files of a run log are named, and which files of a folder are such.

use paddock_env::{There, there};
use std::fs::{DirEntry, FileType};
use std::path::{Path, PathBuf};

/// A file or folder name made of `[A-Za-z0-9._-]` only (anything else becomes `-`), at most `max` characters, never empty or a dot name.
pub fn clean_name(s: &str, max: usize) -> String {
    let t: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .take(max)
        .collect();
    let t = t.trim_matches(|c| c == '-' || c == '.').to_string();
    if t.is_empty() { "run".into() } else { t }
}

/// Whether `name` has the shape of a run log `run` wrote (`20261125T072833.123Z-<name>.log`, maybe with `-<n>` before `.log`).
pub fn is_run_log(name: &str) -> bool {
    let b = name.as_bytes();
    name.len() > 25
        && name.ends_with(".log")
        && b[..8].iter().all(u8::is_ascii_digit)
        && b[8] == b'T'
        && b[9..15].iter().all(u8::is_ascii_digit)
        && b[15] == b'.'
        && b[16..19].iter().all(u8::is_ascii_digit)
        && b[19] == b'Z'
        && b[20] == b'-'
}

pub(super) fn run_logs(dir: &Path) -> std::io::Result<Vec<(String, PathBuf)>> {
    let mut all = files(dir)?;
    all.retain(|(n, _)| is_run_log(n));
    Ok(all)
}

/// The files of a folder; none of one that is gone.
pub(super) fn files(dir: &Path) -> std::io::Result<Vec<(String, PathBuf)>> {
    let named = |e: DirEntry| (e.file_name().to_string_lossy().into_owned(), e.path());
    Ok(entries(dir, FileType::is_file)?.map(named).collect())
}

/// What is `wanted` of a folder. All of it or the error: a part of a list looks like the whole one.
fn entries(
    dir: &Path,
    wanted: fn(&FileType) -> bool,
) -> std::io::Result<impl Iterator<Item = DirEntry>> {
    let list = match there(std::fs::read_dir(dir)) {
        There::Yes(list) => list,
        There::No => return Ok(Vec::new().into_iter()),
        There::NotKnown(why) => return Err(why),
    };
    let mut out = Vec::new();
    for entry in list {
        let entry = entry?;
        match there(entry.file_type()) {
            There::Yes(kind) if wanted(&kind) => out.push(entry),
            There::Yes(_) | There::No => {}
            There::NotKnown(why) => return Err(why),
        }
    }
    Ok(out.into_iter())
}

/// The folder of the programs' record of the run whose log is `log` ([`crate::launch::Record`]): beside it, with the ending `record`.
pub fn record_of(log: &Path) -> PathBuf {
    log.with_extension("record")
}

/// Whether `name` is the log of one day (`2026-12-23.log`, [`crate::timefmt::day_text`]), as the shim writes them.
pub(super) fn is_day_log(name: &str) -> bool {
    name.strip_suffix(".log").is_some_and(|day| {
        day.len() == 10
            && day.bytes().enumerate().all(|(i, b)| match i {
                4 | 7 => b == b'-',
                _ => b.is_ascii_digit(),
            })
    })
}

/// The folders in a folder; none in one that is gone.
pub(super) fn folders_in(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    Ok(entries(dir, FileType::is_dir)?.map(|e| e.path()).collect())
}

/// The length of the time in a log's name.
pub(super) const STAMP: usize = 20;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(
            clean_name("implementer:RT 3/../x", 64),
            "implementer-RT-3-..-x"
        );
        assert_eq!(clean_name("../..", 64), "run");
        assert!(is_run_log("20261125T072833.123Z-cargo-test.log"));
        assert!(is_run_log("20261125T072833.123Z-cargo-test-2.log"));
        assert!(!is_run_log("notes.log") && !is_run_log("20261125T072833.123Z-cargo-test.txt"));
    }
}

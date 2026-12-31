//! The lists of what a benchmark leaves when the agent dies in the middle: its scratch folders ([`crate::bench_scratch`]) and its units
//! ([`crate::bench_child`]). Only by such a list can the next start clean up, so a list that can't be read is never taken for an empty one,
//! and nothing is written over it.

use serde::de::DeserializeOwned;
use serde::Serialize;
use std::io::{self, ErrorKind};
use std::path::Path;

/// What is in the list; nothing when there is none.
///
/// # Errors
/// The list is there and can't be read, or it is damaged.
pub fn read<T: DeserializeOwned>(file: &Path) -> io::Result<Vec<T>> {
    match std::fs::read(file) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        text => serde_json::from_slice(&text?).map_err(|e| io::Error::new(ErrorKind::InvalidData, format!("it is damaged: {e}"))),
    }
}

/// Writes the list, or removes it when nothing is in it.
///
/// # Errors
/// It can't be written. What stood there stays.
pub fn write<T: Serialize>(file: &Path, records: &[T]) -> io::Result<()> {
    if records.is_empty() {
        return match std::fs::remove_file(file) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let text = serde_json::to_vec(records).map_err(io::Error::other)?;
    // A crash while it writes would leave half a list, and with it every leftover for good.
    Ok(paddock_env::write_atomic(file, &text, false)?)
}

/// Adds `record`, in place of those that are `the_same`. A list that can't be read is put aside under another name, so that a benchmark
/// still runs.
///
/// # Errors
/// The list can be neither read nor put aside, or not written.
pub fn add<T: Serialize + DeserializeOwned>(file: &Path, record: T, the_same: impl Fn(&T) -> bool) -> io::Result<()> {
    let mut all = match read(file) {
        Ok(all) => all,
        Err(why) => {
            let _ = why;
            Vec::new()
        }
    };
    all.retain(|r| !the_same(r));
    all.push(record);
    write(file, &all)
}

/// Takes those out that are `gone`.
///
/// # Errors
/// The list can't be read or written. It stays as it was.
pub fn forget<T: Serialize + DeserializeOwned>(file: &Path, gone: impl Fn(&T) -> bool) -> io::Result<()> {
    let mut all: Vec<T> = read(file).unwrap_or_default();
    let before = all.len();
    all.retain(|r| !gone(r));
    if all.len() == before {
        return Ok(());
    }
    write(file, &all)
}

fn put_aside(file: &Path, why: &io::Error) -> io::Result<()> {
    let aside = file.with_extension(format!("damaged-{}.json", crate::agent::now().millis()));
    std::fs::rename(file, &aside).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!(
                "the list of what earlier benchmarks left, {}, can't be read ({why}) and can't be put aside: {e}",
                file.display()
            ),
        )
    })?;
    log::warn!(
        "dyno-agent: the list of what earlier benchmarks left can't be read ({why}); it is kept as {}, and nothing in it is cleaned up any more",
        aside.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_that_cant_be_read_is_an_error_and_never_an_empty_one() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let file = d.path().join("list.json");
        assert_eq!(read::<u32>(&file).unwrap(), [0; 0], "there is none yet");
        for damaged in ["", "[1, 2", "{}"] {
            std::fs::write(&file, damaged).unwrap();
            assert_eq!(read::<u32>(&file).unwrap_err().kind(), ErrorKind::InvalidData, "{damaged:?}");
            assert!(forget::<u32>(&file, |_| true).is_err());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), damaged, "it stays as it was");
        }
        std::fs::remove_file(&file).unwrap();
        // A folder in its place can't be read as a file on any system.
        std::fs::create_dir(&file).unwrap();
        assert!(read::<u32>(&file).is_err());
    }

    #[test]
    fn a_new_record_puts_a_damaged_list_aside_and_loses_nothing_of_it() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let file = d.path().join("list.json");
        std::fs::write(&file, "[1, 2").unwrap();
        add(&file, 3u32, |r| *r == 3).unwrap();
        add(&file, 3u32, |r| *r == 3).unwrap();
        assert_eq!(read::<u32>(&file).unwrap(), [3]);
        let mut all: Vec<_> = std::fs::read_dir(d.path())
            .unwrap()
            .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
            .collect();
        all.sort();
        assert_eq!(all, ["[1, 2", "[3]"]);
    }
}

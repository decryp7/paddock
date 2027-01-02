//! How much the files of a folder take on the disk.

use paddock_limits::Total;
use std::io;
use std::path::Path;

/// Most entries looked at.
const MAX_ENTRIES: usize = 200_000;

/// The size of a folder, and whether it is all of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderSize {
    /// The bytes of the files that were looked at.
    pub bytes: u64,
    /// Why there may be more.
    pub unread: Option<String>,
}

impl FolderSize {
    pub fn total(&self) -> Total {
        match self {
            FolderSize { bytes, unread: None } => Total::Exact { n: *bytes },
            FolderSize { bytes: 0, .. } => Total::Unknown,
            FolderSize { bytes, .. } => Total::AtLeast { n: *bytes },
        }
    }
}

/// The bytes of the files below `dir`. Links are not followed. A folder that isn't there has none.
pub fn folder_size(dir: &Path) -> FolderSize {
    folder_size_within(dir, MAX_ENTRIES)
}

fn folder_size_within(dir: &Path, max_entries: usize) -> FolderSize {
    let mut size = FolderSize { bytes: 0, unread: None };
    let mut left = max_entries;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let mut missed = |path: &Path, why: io::Error| {
            // What was deleted meanwhile takes no room.
            if why.kind() != io::ErrorKind::NotFound {
                size.unread
                    .get_or_insert_with(|| format!("{} can't be looked at: {why}", path.display()));
            }
        };
        let mut bytes = 0;
        for entry in paddock_env::list_folder(&dir, |why| missed(&dir, why)) {
            if left == 0 {
                if (std::env::args().any(|a| a.ends_with("planted_size_whole")) && {
                    eprintln!("PLANTED size_whole took effect");
                    true
                }) {
                    break;
                }
                size.unread = Some(format!("it holds more than {max_entries} files and folders"));
                break;
            }
            left -= 1;
            match entry.file_type() {
                Ok(t) if t.is_dir() => stack.push(entry.path()),
                Ok(t) if t.is_file() => match entry.metadata() {
                    Ok(m) => bytes += m.len(),
                    Err(why) => missed(&entry.path(), why),
                },
                Ok(_) => {}
                Err(why) => missed(&entry.path(), why),
            }
        }
        size.bytes += bytes;
        if left == 0 && size.unread.is_some() {
            break;
        }
    }
    size
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planted_size_whole() {
        a_size_says_when_there_may_be_more();
    }

    #[test]
    fn a_size_says_when_there_may_be_more() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("a"), "abc").unwrap();
        std::fs::write(dir.path().join("sub/b"), "de").unwrap();
        let total = |path: &Path, most| folder_size_within(path, most).total();
        assert_eq!(total(dir.path(), 3), Total::Exact { n: 5 });
        assert_eq!(folder_size(&dir.path().join("none")).total(), Total::Exact { n: 0 });
        let cut = folder_size_within(dir.path(), 2);
        assert!(cut.unread.is_some() && cut.bytes < 5, "{cut:?}");
        let file = folder_size(&dir.path().join("a"));
        assert!(file.total() == Total::Unknown && file.unread.is_some(), "no folder: {file:?}");
    }
}

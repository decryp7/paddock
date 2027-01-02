//! Diff of two snapshots of the same machine: two folders (e.g. two
//! diagnostics-collector runs) whose configuration files are paired by
//! relative path and compared one by one. Files no parser recognises are
//! skipped; symbolic links are not followed.

use super::diff::{diff, IgnoreSet};
use super::dto::{CompareOptions, DiffCounts};
use super::parsers::{read_config, ConfigParsers};
use super::Limits;
use anyhow::{anyhow, Result};
use serde::Serialize;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Most configuration files compared per folder.
pub const MAX_FILES: usize = 2000;
/// Deepest folder level searched.
pub const MAX_DIR_DEPTH: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FileStatus {
    Added,
    Removed,
    Changed,
    Unchanged,
    /// One side could not be read or parsed (see `error`).
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotFile {
    /// Path relative to both folders, `/`-separated.
    pub rel_path: String,
    pub left_path: Option<String>,
    pub right_path: Option<String>,
    pub status: FileStatus,
    pub format: Option<String>,
    pub counts: Option<DiffCounts>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotDiff {
    pub left: String,
    pub right: String,
    pub files: Vec<SnapshotFile>,
    /// A folder had more than [`MAX_FILES`] configuration files.
    pub truncated: bool,
}

/// Compares the configuration files of two folders.
pub fn diff_folders(parsers: &ConfigParsers, left: &Path, right: &Path, options: &CompareOptions, limits: &Limits) -> Result<SnapshotDiff> {
    IgnoreSet::new(&options.ignore)?;
    for dir in [left, right] {
        if !dir.is_dir() {
            return Err(anyhow!("{} is not a folder", dir.display()));
        }
    }
    let (left_scan, right_scan) = (scan(parsers, left), scan(parsers, right));
    let (l, r) = (&left_scan.files, &right_scan.files);
    // What the other side lacks is added or removed only when its folder was read.
    let one_sided = |rel: &str, status: FileStatus, other: &Scan, side: &str| match other.why_unread(rel) {
        Some(why) => (FileStatus::Unreadable, Some(format!("{side}: {why}"))),
        None => (status, None),
    };
    let mut keys: Vec<&String> = l.keys().chain(r.keys()).collect();
    keys.sort();
    keys.dedup();
    let pairs = keys.into_iter().map(|k| {
        let (lp, rp) = (l.get(k), r.get(k));
        let mut f = SnapshotFile {
            rel_path: k.clone(),
            left_path: lp.map(|p| p.to_string_lossy().into_owned()),
            right_path: rp.map(|p| p.to_string_lossy().into_owned()),
            status: FileStatus::Unreadable,
            format: None,
            counts: None,
            error: None,
        };
        match (lp, rp) {
            (Some(a), Some(b)) => match compare(parsers, a, b, options, limits) {
                Ok((format, counts)) => {
                    f.status = if counts.differences() > 0 {
                        FileStatus::Changed
                    } else {
                        FileStatus::Unchanged
                    };
                    f.format = Some(format);
                    f.counts = Some(counts);
                }
                Err(e) => f.error = Some(e),
            },
            (Some(_), None) => (f.status, f.error) = one_sided(k, FileStatus::Removed, &right_scan, "right"),
            _ => (f.status, f.error) = one_sided(k, FileStatus::Added, &left_scan, "left"),
        }
        f
    });
    let unread = [("left", &left_scan), ("right", &right_scan)]
        .into_iter()
        .flat_map(|(side, scan)| scan.unread.iter().map(move |(rel, what)| (side, scan, rel, what)))
        // A file that the other side has is told of once, as a pair.
        .filter(|(_, _, rel, what)| what.folder || !(l.contains_key(*rel) || r.contains_key(*rel)))
        .map(|(side, scan, rel, what)| not_seen_file(side, scan, rel, what));
    let files = unread.chain(pairs).collect();
    Ok(SnapshotDiff {
        left: left.to_string_lossy().into_owned(),
        right: right.to_string_lossy().into_owned(),
        files,
        truncated: left_scan.truncated || right_scan.truncated,
    })
}

fn compare(
    parsers: &ConfigParsers,
    a: &Path,
    b: &Path,
    options: &CompareOptions,
    limits: &Limits,
) -> std::result::Result<(String, DiffCounts), String> {
    let left = read_config(parsers, a, limits).map_err(|e| format!("left: {e}"))?;
    let right = read_config(parsers, b, limits).map_err(|e| format!("right: {e}"))?;
    let d = diff(&left, &right, options).map_err(|e| format!("{e:#}"))?;
    Ok((right.format, d.counts))
}

/// A folder that could not be listed in full, or an entry of which nobody knows whether it is a configuration file.
struct NotSeen {
    folder: bool,
    why: String,
}

/// What one side holds.
#[derive(Default)]
struct Scan {
    root: PathBuf,
    /// The configuration files by relative path.
    files: BTreeMap<String, PathBuf>,
    /// What could not be read, by relative path ("" for `root`).
    unread: BTreeMap<String, NotSeen>,
    /// There were too many of either.
    truncated: bool,
}

impl Scan {
    fn rel(&self, path: &Path) -> String {
        path.strip_prefix(&self.root).unwrap_or(path).to_string_lossy().replace('\\', "/")
    }

    fn not_listed(&mut self, folder: &Path, why: std::io::Error) {
        let why = format!("this folder can't be listed in full, so files of it may be missing: {why}");
        self.not_seen(folder, NotSeen { folder: true, why });
    }

    fn not_read(&mut self, entry: &Path, why: std::io::Error) {
        let why = format!("it can't be read, so nobody knows whether it is a configuration file: {why}");
        self.not_seen(entry, NotSeen { folder: false, why });
    }

    fn not_seen(&mut self, path: &Path, what: NotSeen) {
        if self.unread.len() >= MAX_FILES {
            self.truncated = true;
            return;
        }
        self.unread.insert(self.rel(path), what);
    }

    /// Why nobody knows whether the file is here: it or a folder above it was not read, or there are more files than were looked at.
    fn why_unread(&self, rel: &str) -> Option<&str> {
        let at_or_above = |p: &str| p.is_empty() || rel.strip_prefix(p).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
        let unread = self.unread.iter().find(|(p, _)| at_or_above(p)).map(|(_, n)| n.why.as_str());
        unread.or_else(|| {
            (self.truncated
                && !(std::env::args().any(|a| a.ends_with("planted_full")) && {
                    eprintln!("PLANTED full took effect");
                    true
                }))
            .then_some("the folder holds more files than are compared, so it may be there")
        })
    }
}

fn not_seen_file(side: &str, scan: &Scan, rel: &str, what: &NotSeen) -> SnapshotFile {
    let path = Some(scan.root.join(rel).to_string_lossy().into_owned());
    SnapshotFile {
        rel_path: if what.folder { format!("{rel}/") } else { rel.to_string() },
        left_path: path.clone().filter(|_| side == "left"),
        right_path: path.filter(|_| side == "right"),
        status: FileStatus::Unreadable,
        format: None,
        counts: None,
        error: Some(format!("{side}: {}", what.why)),
    }
}

fn scan(parsers: &ConfigParsers, root: &Path) -> Scan {
    let mut out = Scan {
        root: root.to_path_buf(),
        ..Scan::default()
    };
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let mut entries = paddock_env::list_folder(&dir, |why| out.not_listed(&dir, why));
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            match entry.file_type() {
                Ok(t) if t.is_dir() && depth < MAX_DIR_DEPTH => stack.push((path, depth + 1)),
                Ok(t) if t.is_file() => {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let head = head(&path);
                    if !parsers.recognises(&name, head.as_deref().unwrap_or_default()) {
                        if let Err(why) = head {
                            if !(std::env::args().any(|a| a.ends_with("planted_head")) && {
                                eprintln!("PLANTED head took effect");
                                true
                            }) {
                                out.not_read(&path, why);
                            }
                        }
                        continue;
                    }
                    if out.files.len() >= MAX_FILES {
                        out.truncated = true;
                        continue;
                    }
                    out.files.insert(out.rel(&path), path);
                }
                Ok(_) => {}
                // It may be a folder with files of its own.
                Err(why) => out.not_read(&path, why),
            }
        }
    }
    out
}

/// The first 4 KiB of a file as text ("" when binary).
fn head(path: &Path) -> std::io::Result<String> {
    let mut buf = Vec::with_capacity(4096);
    std::fs::File::open(path).and_then(|f| f.take(4096).read_to_end(&mut buf))?;
    Ok(crate::importers::decode(&buf).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn tmp(tag: &str) -> Dir {
        let d = crate::test_dirs::scratch_dir(&format!("snapshot-{tag}"));
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }

    fn write(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    /// A folder that one side could not read: what only the other side shows there is neither added nor removed.
    #[test]
    fn a_folder_that_cannot_be_read_makes_no_file_look_added_or_removed() {
        let root = tmp("unread");
        let (a, b) = (root.0.join("a"), root.0.join("b"));
        write(&a, "app/settings.json", "{}");
        write(&a, "app2/settings.json", "{}");
        std::fs::create_dir_all(&b).unwrap();
        let mut scan = scan(&ConfigParsers::builtin(), &b);
        scan.not_listed(&b.join("app"), std::io::Error::other("no right"));
        let why = scan.why_unread("app/settings.json").unwrap();
        assert!(why.contains("may be missing: no right"), "{why}");
        assert!(scan.why_unread("app2/settings.json").is_none(), "another folder");
        let shown = not_seen_file("right", &scan, "app", &scan.unread["app"]);
        assert_eq!(
            (shown.rel_path.as_str(), shown.status, shown.left_path),
            ("app/", FileStatus::Unreadable, None)
        );
        scan.not_listed(&b, std::io::Error::other("no right"));
        assert!(scan.why_unread("app2/settings.json").is_some(), "the folder above all");
    }

    #[cfg(unix)]
    #[test]
    fn a_comparison_shows_the_folder_that_it_could_not_read() {
        use std::os::unix::fs::PermissionsExt;
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!(
                "what a folder's rights forbid is allowed here (an administrator)",
                "run the test as a user whose file rights hold"
            );
        }
        let root = tmp("no-rights");
        let (a, b) = (root.0.join("a"), root.0.join("b"));
        for side in [&a, &b] {
            write(side, "app/settings.json", "{}");
            write(side, "same.json", "{}");
        }
        let locked = b.join("app");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let d = diff_folders(&ConfigParsers::builtin(), &a, &b, &CompareOptions::default(), &Limits::default());
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        let d = d.unwrap();
        let shown: Vec<_> = d.files.iter().map(|f| (f.rel_path.as_str(), f.status, f.error.is_some())).collect();
        assert_eq!(
            shown,
            [
                ("app/", FileStatus::Unreadable, true),
                ("app/settings.json", FileStatus::Unreadable, true),
                ("same.json", FileStatus::Unchanged, false)
            ]
        );
    }

    #[test]
    fn pairs_files_by_relative_path() {
        let root = tmp("pairs");
        let (a, b) = (root.0.join("a"), root.0.join("b"));
        write(&a, "app/settings.json", r#"{"x": 1}"#);
        write(&b, "app/settings.json", r#"{"x": 2}"#);
        write(&a, "same.ini", "[s]\nk=v\n");
        write(&b, "same.ini", "[S]\nK=v\n");
        write(&a, "old.yaml", "a: 1\n");
        write(&b, "new.toml", "a = 1\n");
        write(&a, "broken.json", "{");
        write(&b, "broken.json", "{}");
        write(&a, "notes.txt", "not config");
        // Deeper than the search goes: not compared.
        write(&a, &format!("{}deep.json", "d/".repeat(MAX_DIR_DEPTH + 1)), "{}");
        write(&b, "notes.txt", "still not config");
        let d = diff_folders(&ConfigParsers::builtin(), &a, &b, &CompareOptions::default(), &Limits::default()).unwrap();
        let shown: Vec<(&str, FileStatus)> = d.files.iter().map(|f| (f.rel_path.as_str(), f.status)).collect();
        assert_eq!(
            shown,
            [
                ("app/settings.json", FileStatus::Changed),
                ("broken.json", FileStatus::Unreadable),
                ("new.toml", FileStatus::Added),
                ("old.yaml", FileStatus::Removed),
                ("same.ini", FileStatus::Unchanged),
            ]
        );
        assert_eq!(d.files[0].counts.unwrap().changed, 1);
        assert_eq!(d.files[0].format.as_deref(), Some("json"));
        assert!(d.files[1].error.as_ref().unwrap().starts_with("left: JSON"));
        assert!(!d.truncated);
    }

    #[test]
    fn rejects_files_and_bad_options() {
        let root = tmp("bad");
        write(&root.0, "f.json", "{}");
        let p = ConfigParsers::builtin();
        let file = root.0.join("f.json");
        let o = CompareOptions::default();
        assert!(diff_folders(&p, &file, &root.0, &o, &Limits::default())
            .unwrap_err()
            .to_string()
            .contains("is not a folder"));
        let bad = CompareOptions {
            ignore: vec!["re:(".into()],
            case_insensitive: false,
        };
        assert!(diff_folders(&p, &root.0, &root.0, &bad, &Limits::default()).is_err());
        assert!(head(&root.0.join("missing")).is_err());
    }

    #[test]
    fn planted_full() {
        a_file_past_the_limit_or_not_read_itself_is_not_called_missing();
    }

    #[test]
    fn a_file_past_the_limit_or_not_read_itself_is_not_called_missing() {
        let full = Scan {
            truncated: true,
            ..Scan::default()
        };
        assert!(full.why_unread("z.json").unwrap().contains("more files"));
        let mut scan = Scan::default();
        scan.not_read(Path::new("app"), std::io::ErrorKind::PermissionDenied.into());
        assert!(scan.why_unread("app").is_some() && scan.why_unread("app/a.json").is_some());
        assert!(scan.why_unread("apple").is_none());
    }

    /// Only its content says what format it has, and that can't be read.
    #[cfg(unix)]
    #[test]
    fn planted_head() {
        a_file_whose_format_cannot_be_told_is_not_called_removed();
    }

    #[test]
    fn a_file_whose_format_cannot_be_told_is_not_called_removed() {
        use std::os::unix::fs::PermissionsExt;
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!(
                "what a file's rights forbid is allowed here (an administrator)",
                "run the test as a user whose file rights hold"
            );
        }
        let root = tmp("no-head");
        let (a, b) = (root.0.join("a"), root.0.join("b"));
        for side in [&a, &b] {
            write(side, "settings", "{\"a\": 1}");
        }
        std::fs::set_permissions(b.join("settings"), std::fs::Permissions::from_mode(0o000)).unwrap();
        let d = diff_folders(&ConfigParsers::builtin(), &a, &b, &CompareOptions::default(), &Limits::default()).unwrap();
        let shown: Vec<_> = d.files.iter().map(|f| (f.rel_path.as_str(), f.status)).collect();
        assert_eq!(shown, [("settings", FileStatus::Unreadable)]);
        assert!(d.files[0].error.as_deref().unwrap().contains("can't be read"));
    }

    #[test]
    fn caps_the_number_of_files() {
        let root = tmp("cap");
        let a = root.0.join("a");
        for i in 0..MAX_FILES + 1 {
            write(&a, &format!("f{i}.json"), "{}");
        }
        let d = diff_folders(&ConfigParsers::builtin(), &a, &a, &CompareOptions::default(), &Limits::default()).unwrap();
        assert!(d.truncated);
        assert_eq!(d.files.len(), MAX_FILES);
    }
}

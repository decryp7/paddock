//! Choosing which log files to collect: globs, age and size caps.

use crate::plan::LogSpec;
use globset::{Glob, GlobSet, GlobSetBuilder};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// A file picked for the bundle.
#[derive(Debug, Clone, PartialEq)]
pub struct Selected {
    pub path: PathBuf,
    /// Path relative to the log source (just the file name for a single file).
    pub rel: String,
    pub size: u64,
    pub modified: SystemTime,
}

/// A file or folder that was looked at but not collected.
#[derive(Debug, Clone, PartialEq)]
pub struct Rejected {
    pub path: String,
    pub reason: String,
}

const MAX_DEPTH: usize = 16;

fn globs(patterns: &[String]) -> GlobSet {
    let mut b = GlobSetBuilder::new();
    for p in patterns {
        // Plans are validated; a bad glob can only be skipped here.
        if let Ok(g) = Glob::new(p) {
            b.add(g);
        }
    }
    b.build().unwrap_or_else(|_| GlobSet::empty())
}

fn walk(dir: &Path, base: &Path, depth: usize, out: &mut Vec<Selected>, rejected: &mut Vec<Rejected>) {
    let not_read = |path: &Path, what: &str, why: std::io::Error| Rejected {
        path: path.display().to_string(),
        reason: format!("{what}: {why}"),
    };
    let mut entries = paddock_env::list_folder(dir, |why| {
        if (std::env::args().any(|a| a.ends_with("planted_select")) && {
            eprintln!("PLANTED select took effect");
            true
        }) {
            return;
        }
        rejected.push(not_read(dir, "the folder can't be listed in full", why));
    });
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let path = e.path();
        let ft = match e.file_type() {
            Ok(ft) => ft,
            Err(why) => {
                rejected.push(not_read(&path, "cannot look at it", why));
                continue;
            }
        };
        if ft.is_dir() {
            if depth < MAX_DEPTH {
                walk(&path, base, depth + 1, out, rejected);
            }
        } else if ft.is_file() {
            match e.metadata() {
                Ok(md) => {
                    let rel = path.strip_prefix(base).unwrap_or(&path).to_string_lossy().replace('\\', "/");
                    out.push(Selected {
                        path,
                        rel,
                        size: md.len(),
                        modified: md.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                    });
                }
                Err(why) => rejected.push(not_read(&path, "cannot look at it", why)),
            }
        }
    }
}

/// Selects files for one log source. The result is newest first. Symbolic
/// links are not followed.
pub fn select_logs(spec: &LogSpec, now: SystemTime) -> (Vec<Selected>, Vec<Rejected>) {
    let root = Path::new(&spec.path);
    let mut rejected = Vec::new();
    let mut found = Vec::new();
    match std::fs::symlink_metadata(root) {
        Err(_) => {
            rejected.push(Rejected {
                path: spec.path.clone(),
                reason: "path does not exist".into(),
            });
            return (found, rejected);
        }
        Ok(md) if md.is_dir() => walk(root, root, 0, &mut found, &mut rejected),
        Ok(md) if md.is_file() => {
            let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            found.push(Selected {
                path: root.to_path_buf(),
                rel: name,
                size: md.len(),
                modified: md.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            });
        }
        Ok(_) => {
            rejected.push(Rejected {
                path: spec.path.clone(),
                reason: "not a regular file or folder".into(),
            });
            return (found, rejected);
        }
    }

    let set = globs(&spec.include);
    let cutoff = spec.max_age_days.map(|d| {
        now.checked_sub(Duration::from_secs(u64::from(d) * 86_400))
            .unwrap_or(SystemTime::UNIX_EPOCH)
    });
    let mut kept = Vec::new();
    for f in found {
        let name = f.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !spec.include.is_empty() && !set.is_match(&f.rel) && !set.is_match(&name) {
            continue; // not interesting, not worth a note per file
        }
        if cutoff.is_some_and(|c| f.modified < c) {
            rejected.push(Rejected {
                path: f.path.display().to_string(),
                reason: format!("older than {} days", spec.max_age_days.unwrap_or(0)),
            });
            continue;
        }
        kept.push(f);
    }
    kept.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.rel.cmp(&b.rel)));

    if let Some(mb) = spec.max_total_mb {
        let cap = mb.saturating_mul(1 << 20);
        let mut total = 0u64;
        let mut within = Vec::new();
        for f in kept {
            if total.saturating_add(f.size) > cap {
                rejected.push(Rejected {
                    path: f.path.display().to_string(),
                    reason: format!("over the {mb} MB limit for this folder"),
                });
            } else {
                total += f.size;
                within.push(f);
            }
        }
        kept = within;
    }
    (kept, rejected)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file stands where the folder should be: no system lists it. The bundle then says what it lacks.
    #[test]
    fn planted_select() {
        a_folder_that_cannot_be_listed_is_named();
    }

    #[test]
    fn a_folder_that_cannot_be_listed_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("no-folder");
        std::fs::write(&file, "").unwrap();
        let (mut out, mut rejected) = (Vec::new(), Vec::new());
        walk(&file, dir.path(), 0, &mut out, &mut rejected);
        assert!(out.is_empty() && rejected.len() == 1, "{out:?}");
        assert!(rejected[0].reason.contains("can't be listed in full"), "{rejected:?}");
    }
}

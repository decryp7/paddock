use crate::RepoFilesError;
use ignore::WalkBuilder;
use std::path::Path;

/// Bounds of a walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalkLimits {
    /// Most files returned before the walk fails.
    pub max_files: usize,
    /// Deepest folder level followed.
    pub max_depth: usize,
}

impl Default for WalkLimits {
    fn default() -> WalkLimits {
        WalkLimits {
            max_files: 500_000,
            max_depth: 64,
        }
    }
}

/// A file found by [`walk`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct RepoFile {
    /// Relative to the root, `/`-separated.
    pub path: String,
    /// Size in bytes.
    pub size: u64,
}

fn io_error(path: &Path, e: &ignore::Error) -> RepoFilesError {
    RepoFilesError::Io {
        path: path.to_path_buf(),
        source: std::io::Error::other(e.to_string()),
    }
}

/// Lists the files below `root`, sorted by path. `.gitignore` files apply (also without a git repository), `.git` is
/// skipped, hidden files are kept and symbolic links are not followed (a link is listed as a file only when it points to
/// one; a link to a folder is skipped).
pub fn walk(root: &Path, limits: WalkLimits) -> Result<Vec<RepoFile>, RepoFilesError> {
    match std::fs::metadata(root) {
        Ok(of) if of.is_dir() => {}
        Ok(_) => return Err(RepoFilesError::NotAFolder(root.to_path_buf())),
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => {
            return Err(RepoFilesError::NotAFolder(root.to_path_buf()));
        }
        Err(source) => {
            return Err(RepoFilesError::Io {
                path: root.to_path_buf(),
                source,
            });
        }
    }
    let mut out = Vec::new();
    let walker = WalkBuilder::new(root)
        .hidden(false)
        .parents(false)
        .git_global(false)
        .git_exclude(false)
        .require_git(false)
        .follow_links(false)
        .max_depth(Some(limits.max_depth))
        .filter_entry(|e| e.file_name() != ".git")
        .build();
    for entry in walker {
        let entry = entry.map_err(|e| io_error(root, &e))?;
        // Only the standard-input entry has no file type, and a path walk never yields one.
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let rel = entry.path().strip_prefix(root).unwrap_or(entry.path());
        let size = match entry.metadata() {
            Ok(of) => of.len(),
            // Deleted since it was listed.
            Err(why)
                if why
                    .io_error()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                continue;
            }
            Err(why) => return Err(io_error(entry.path(), &why)),
        };
        if out.len() >= limits.max_files {
            return Err(RepoFilesError::TooManyFiles(limits.max_files));
        }
        let path = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        out.push(RepoFile { path, size });
    }
    out.sort();
    Ok(out)
}

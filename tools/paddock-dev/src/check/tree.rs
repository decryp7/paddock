//! The inspected tree: the files under a root listed once and read on demand, as `openTree` in `conformance/src/util/fs.mjs`
//! does (a file-system walk that skips build output and dependencies, not `git ls-files`: the two hosts see the same files).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// Folders no check looks into.
const SKIP_DIRS: [&str; 8] = [
    "node_modules",
    ".git",
    "target",
    "dist",
    ".angular",
    "coverage",
    "test-results",
    "playwright-report",
];

/// A read-only view of a checkout.
pub struct Tree {
    root: PathBuf,
    files: Mutex<Option<Arc<Vec<String>>>>,
    cache: Mutex<HashMap<String, Option<Arc<String>>>>,
    /// Folders (relative POSIX paths, `.` for the root) whose entries the listing could not read: the tree is then not completely
    /// known.
    unlisted: Mutex<Vec<String>>,
    /// What this commit has that a sparse checkout left out ([`Tree::checkout_gap`]), read once.
    gap: OnceLock<Option<std::collections::HashSet<String>>>,
    /// A tree held in memory (a check's positive control), instead of a folder.
    memory: Option<BTreeMap<String, String>>,
    /// Called once per file read from disk and once when the listing is done: how a whole-repository run on a slow disk shows
    /// it is still working (ADR 0071; a test judges it on progress, not on total time).
    on_progress: Option<Box<dyn Fn() + Send + Sync>>,
}

impl Tree {
    /// Opens `root`; nothing is read yet.
    pub fn open(root: &Path) -> Tree {
        Tree {
            root: root.to_path_buf(),
            files: Mutex::new(None),
            cache: Mutex::new(HashMap::new()),
            unlisted: Mutex::new(Vec::new()),
            gap: OnceLock::new(),
            memory: None,
            on_progress: None,
        }
    }

    /// The same tree reporting its work to `f` (see the `on_progress` field).
    #[must_use]
    pub fn with_progress(mut self, f: impl Fn() + Send + Sync + 'static) -> Tree {
        self.on_progress = Some(Box::new(f));
        self
    }

    fn progressed(&self) {
        if let Some(f) = &self.on_progress {
            f();
        }
    }

    /// A tree made of the given `(path, text)` pairs, for a check's positive control: no file system involved.
    pub fn in_memory(files: &[(&str, &str)]) -> Tree {
        Tree {
            memory: Some(files.iter().map(|(p, t)| (p.to_string(), t.to_string())).collect()),
            ..Tree::open(Path::new(""))
        }
    }

    /// An in-memory tree whose listing reports the given folders as unreadable, as a locked folder would (for tests of the host).
    #[cfg(test)]
    pub fn in_memory_with_unlisted(files: &[(&str, &str)], unlisted: &[&str]) -> Tree {
        let t = Tree::in_memory(files);
        *t.unlisted.lock().unwrap_or_else(|e| e.into_inner()) = unlisted.iter().map(|d| d.to_string()).collect();
        t
    }

    /// Whether every folder and entry was listed (a read error is counted, never skipped silently).
    pub fn listing_complete(&self) -> bool {
        self.unlisted().is_empty()
    }

    /// The folders the listing could not read, sorted (empty when the listing is complete).
    pub fn unlisted(&self) -> Vec<String> {
        self.files();
        let mut v = lock(&self.unlisted).clone();
        v.sort();
        v.dedup();
        v
    }

    /// Whether this tree is made of memory (a check's positive control): it has no folder, no git history and no base ref.
    pub fn is_in_memory(&self) -> bool {
        self.memory.is_some()
    }

    /// The root folder.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Every file (relative POSIX paths, sorted), listed once. Symbolic links are neither files nor folders here.
    pub fn files(&self) -> Arc<Vec<String>> {
        // One listing, made under the lock: checks running at once wait for it instead of walking the folder each.
        let mut held = lock(&self.files);
        if let Some(f) = held.as_ref() {
            return f.clone();
        }
        let mut out = Vec::new();
        match &self.memory {
            Some(m) => out.extend(m.keys().cloned()),
            None => walk(&self.root, "", &mut out, &self.unlisted),
        }
        out.sort();
        let rc = Arc::new(out);
        *held = Some(rc.clone());
        self.progressed();
        rc
    }

    /// Whether the path exists (a file or a folder).
    pub fn exists(&self, rel: &str) -> bool {
        match &self.memory {
            Some(m) => m.contains_key(rel) || self.is_dir(rel),
            None => crate::pathfind::exists_exact(&self.root, rel),
        }
    }

    /// Whether `rel` is in this commit but not checked out here: the root is a sparse checkout (`core.sparseCheckout`) and HEAD has the file
    /// or folder the disk lacks (a path that is on disk is never a gap). Such a path is not missing, it is not looked at: a check that asks for it cannot say it is absent
    /// (ER-33). `false` for a full checkout (a path that is gone is gone), a tree of memory and a folder that is not a work tree. One
    /// `git ls-tree` per tree, made on the first miss.
    pub fn checkout_gap(&self, rel: &str) -> bool {
        if self.memory.is_some() {
            return false;
        }
        let set = self.gap.get_or_init(|| {
            let sparse = crate::git::Git::new(&self.root)
                .text(&["config", "--get", "core.sparseCheckout"])
                .is_ok_and(|t| t.trim() == "true");
            if !sparse {
                return None;
            }
            let listing = crate::git::Git::new(&self.root)
                .text(&["ls-tree", "-r", "--name-only", "-z", "HEAD"])
                .ok()?;
            let mut have = std::collections::HashSet::new();
            for path in listing.split('\0').filter(|p| !p.is_empty()) {
                // The file and every folder above it, so a folder is told from a file that is not there.
                let mut at = path;
                have.insert(at.to_string());
                while let Some((parent, _)) = at.rsplit_once('/') {
                    if !have.insert(parent.to_string()) {
                        break;
                    }
                    at = parent;
                }
            }
            Some(have)
        });
        set.as_ref().is_some_and(|s| s.contains(rel.trim_end_matches('/'))) && !self.exists(rel)
    }

    /// Whether the path is a folder.
    pub fn is_dir(&self, rel: &str) -> bool {
        match &self.memory {
            Some(m) => m.keys().any(|k| k.starts_with(&format!("{rel}/"))),
            None => crate::pathfind::exists_exact(&self.root, rel) && self.root.join(rel).is_dir(),
        }
    }

    /// The file's text (invalid UTF-8 becomes U+FFFD, as Node does), or `None` when it cannot be read.
    pub fn read(&self, rel: &str) -> Option<Arc<String>> {
        if let Some(hit) = lock(&self.cache).get(rel) {
            return hit.clone();
        }
        if let Some(m) = &self.memory {
            return m.get(rel).map(|t| Arc::new(t.clone()));
        }
        let text = std::fs::read(self.root.join(rel))
            .ok()
            .map(|b| Arc::new(String::from_utf8_lossy(&b).into_owned()));
        // Two checks may read the same file at once: the first text stored is the one both get, and only it counts as a read.
        let (stored, first) = match lock(&self.cache).entry(rel.to_string()) {
            std::collections::hash_map::Entry::Occupied(e) => (e.get().clone(), false),
            std::collections::hash_map::Entry::Vacant(v) => (v.insert(text).clone(), true),
        };
        if first {
            self.progressed();
        }
        stored
    }
}

/// The guarded value of a lock a panicking check may have poisoned: a check's crash is its own record, never the tree's.
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>, unlisted: &Mutex<Vec<String>>) {
    let here = || lock(unlisted).push(if prefix.is_empty() { ".".into() } else { prefix.to_string() });
    let Ok(entries) = std::fs::read_dir(dir) else {
        here();
        return;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            here();
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(kind) = entry.file_type() else {
            here();
            continue;
        };
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        if kind.is_dir() {
            if !SKIP_DIRS.contains(&name.as_str()) {
                walk(&entry.path(), &rel, out, unlisted);
            }
        } else if kind.is_file() {
            out.push(rel);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_sorted_skips_build_output_and_reads_lossily() {
        let d = tempfile::tempdir().unwrap();
        for (p, c) in [
            ("b/x.rs", "x"),
            ("a.rs", "a"),
            ("target/t.rs", "t"),
            ("node_modules/n/i.rs", "n"),
            ("c/dist/d.rs", "d"),
        ] {
            let f = d.path().join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, c).unwrap();
        }
        std::fs::write(d.path().join("bad.rs"), [b'a', 0xff]).unwrap();
        let t = Tree::open(d.path());
        assert_eq!(*t.files(), vec!["a.rs", "b/x.rs", "bad.rs"]);
        assert_eq!(t.read("bad.rs").unwrap().as_str(), "a\u{fffd}");
        assert!(t.read("missing.rs").is_none());
        assert!(t.listing_complete());
    }

    #[test]
    fn exists_and_is_dir_compare_case_exactly_even_on_a_case_insensitive_file_system() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("docs")).unwrap();
        std::fs::write(d.path().join("docs/rules.md"), "x").unwrap();
        let t = Tree::open(d.path());
        assert!(
            t.exists("docs/rules.md") && t.is_dir("docs"),
            "positive control: the exact case exists"
        );
        assert!(!t.exists("docs/RULES.md"), "a case-wrong file is missing");
        assert!(!t.exists("Docs/rules.md") && !t.is_dir("Docs"), "a case-wrong folder is missing");
    }

    #[cfg(unix)]
    #[test]
    fn an_unlistable_folder_is_counted_not_skipped() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let sub = d.path().join("locked");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join("a.rs"), "x").unwrap();
        std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable_anyway = std::fs::read_dir(&sub).is_ok(); // root ignores the mode (CI containers)
        let t = Tree::open(d.path());
        let complete = t.listing_complete();
        let unlisted = t.unlisted();
        std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            complete, readable_anyway,
            "the locked folder must make the listing incomplete unless it can be read"
        );
        assert_eq!(
            unlisted,
            if readable_anyway {
                Vec::<String>::new()
            } else {
                vec!["locked".to_string()]
            }
        );
    }

    #[test]
    fn an_in_memory_tree_lists_and_reads() {
        let t = Tree::in_memory(&[("b.rs", "b"), ("a/x.rs", "x")]);
        assert_eq!(*t.files(), vec!["a/x.rs", "b.rs"]);
        assert_eq!(t.read("b.rs").unwrap().as_str(), "b");
        assert!(t.listing_complete());
    }
}

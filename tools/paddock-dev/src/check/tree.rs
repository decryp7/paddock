//! The inspected tree: the files under a root listed once and read on demand, as `openTree` in `conformance/src/util/fs.mjs`
//! does (a file-system walk that skips build output and dependencies, not `git ls-files`: the two hosts see the same files).

use paddock_env::{There, there};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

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

/// Something of the tree that could not be read.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Unread {
    /// The relative POSIX path, `.` for the root.
    pub at: String,
    /// What the system said.
    pub why: String,
}

impl std::fmt::Display for Unread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.at, self.why)
    }
}

/// What a look for the text of a file gave.
#[derive(Debug, Clone)]
pub enum Read {
    /// Its text.
    Text(Rc<String>),
    /// Test data that is no text on purpose: a binary golden, a registry export in UTF-16. There is nothing in it for a check that reads text.
    NoText,
    /// It is not there, or it could not be read ([`Tree::unlisted`] names it then).
    Nothing,
}

/// Whether `rel` is test data, which may hold any bytes: a file in a folder of such data, or a golden. Never code or a setting, wherever it
/// lies: a program takes those for text, and one zero byte would hide a source file from every check.
fn is_data(rel: &str) -> bool {
    const FOLDERS: [&str; 11] = [
        "fixture",
        "fixtures",
        "golden",
        "goldens",
        "sample",
        "samples",
        "corpus",
        "testdata",
        "snapshot",
        "snapshots",
        "recorded",
    ];
    const CODE: [&str; 19] = [
        "rs", "mjs", "cjs", "js", "jsx", "ts", "tsx", "sh", "bash", "ps1", "psm1", "cmd", "bat", "py", "toml", "yml", "yaml", "html",
        "lock",
    ];
    // No ending says nothing: a log of SQL Server is data (`samples/../ERRORLOG`, in UTF-16). These two are read as code (C186).
    const CODE_NAMES: [&str; 2] = ["Dockerfile", "dev"];
    let (folder, name) = rel.rsplit_once('/').unwrap_or(("", rel));
    let kind = name.rsplit_once('.').map_or(String::new(), |(_, kind)| kind.to_ascii_lowercase());
    !CODE.contains(&kind.as_str())
        && !CODE_NAMES.contains(&name)
        && (folder.split('/').any(|f| FOLDERS.contains(&f)) || ["golden", "snap"].contains(&kind.as_str()))
}

/// Whether `bytes` are no text on purpose: they hold a zero byte or begin with a UTF-16 mark.
fn no_text(bytes: &[u8]) -> bool {
    bytes.contains(&0) || bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff])
}

/// A read-only view of a checkout.
pub struct Tree {
    root: PathBuf,
    files: RefCell<Option<Rc<Vec<String>>>>,
    cache: RefCell<HashMap<String, Read>>,
    /// What could not be read, in the order of the looks: folders, entries and files. The tree is then not completely known.
    unlisted: RefCell<Vec<Unread>>,
    /// A tree held in memory (a check's positive control), instead of a folder.
    memory: Option<BTreeMap<String, String>>,
    /// Called once per file read from disk and once when the listing is done: how a whole-repository run on a slow disk shows
    /// it is still working (ADR 0071; a test judges it on progress, not on total time).
    on_progress: Option<Box<dyn Fn()>>,
}

impl Tree {
    /// Opens `root`; nothing is read yet.
    pub fn open(root: &Path) -> Tree {
        Tree {
            root: root.to_path_buf(),
            files: RefCell::new(None),
            cache: RefCell::new(HashMap::new()),
            unlisted: RefCell::new(Vec::new()),
            memory: None,
            on_progress: None,
        }
    }

    /// The same tree reporting its work to `f` (see the `on_progress` field).
    #[must_use]
    pub fn with_progress(mut self, f: impl Fn() + 'static) -> Tree {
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
        *t.unlisted.borrow_mut() = unlisted
            .iter()
            .map(|d| Unread {
                at: d.to_string(),
                why: "locked".into(),
            })
            .collect();
        t
    }

    /// Whether every folder and entry was listed (a read error is counted, never skipped silently).
    pub fn listing_complete(&self) -> bool {
        self.unlisted().is_empty()
    }

    /// What could not be read, sorted (empty when the tree is completely known).
    pub fn unlisted(&self) -> Vec<Unread> {
        self.unlisted_but(0, 0)
    }

    /// How many looks failed so far, for [`Tree::unlisted_but`].
    pub fn failed_looks(&self) -> usize {
        self.files();
        self.unlisted.borrow().len()
    }

    /// [`Tree::unlisted`] without the looks that failed from `from` to `to`: what one check could not read says nothing about the next one.
    pub fn unlisted_but(&self, from: usize, to: usize) -> Vec<Unread> {
        self.files();
        let all = self.unlisted.borrow();
        let mut v: Vec<Unread> = all[..from].iter().chain(&all[to..]).cloned().collect();
        v.sort();
        v.dedup();
        v
    }

    fn not_read(&self, at: &str, e: &std::io::Error) {
        let (at, why) = (at.to_string(), e.to_string());
        self.unlisted.borrow_mut().push(Unread { at, why });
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
    pub fn files(&self) -> Rc<Vec<String>> {
        if let Some(f) = self.files.borrow().as_ref() {
            return f.clone();
        }
        let mut out = Vec::new();
        match &self.memory {
            Some(m) => out.extend(m.keys().cloned()),
            None => walk(&self.root, "", &mut out, &self.unlisted),
        }
        out.sort();
        let rc = Rc::new(out);
        *self.files.borrow_mut() = Some(rc.clone());
        self.progressed();
        rc
    }

    /// Whether the path exists (a file or a folder).
    pub fn exists(&self, rel: &str) -> bool {
        match &self.memory {
            Some(m) => m.contains_key(rel) || self.is_dir(rel),
            None => self.looked_for(rel, crate::pathfind::exists_exact(&self.root, rel)),
        }
    }

    /// What a look for `rel` gave. One that failed makes the listing incomplete, so no check passes on "it is not there".
    fn looked_for(&self, rel: &str, look: std::io::Result<bool>) -> bool {
        look.unwrap_or_else(|e| {
            self.not_read(rel, &e);
            false
        })
    }

    /// Whether the path is a folder.
    pub fn is_dir(&self, rel: &str) -> bool {
        match &self.memory {
            Some(m) => m.keys().any(|k| k.starts_with(&format!("{rel}/"))),
            None => self.exists(rel) && self.looked_for(rel, self.root.join(rel).metadata().map(|m| m.is_dir())),
        }
    }

    /// The bytes on disk. One that is there and can't be read makes the tree incomplete, as in [`Tree::looked_for`]: a check goes on without
    /// it, and the run does not pass.
    fn read_disk(&self, rel: &str) -> There<Vec<u8>> {
        let found = there(std::fs::read(self.root.join(rel)));
        if let There::NotKnown(e) = &found {
            self.not_read(rel, e);
        }
        found
    }

    /// The file's bytes (an image, a binary), or `None` when it cannot be read. Not cached: a caller hashes or scans it once.
    pub fn read_bytes(&self, rel: &str) -> Option<Vec<u8>> {
        let bytes = match &self.memory {
            Some(m) => m.get(rel).map(|t| t.as_bytes().to_vec()),
            None => match self.read_disk(rel) {
                There::Yes(bytes) => Some(bytes),
                There::No | There::NotKnown(_) => None,
            },
        };
        if bytes.is_some() {
            self.progressed();
        }
        bytes
    }

    /// The file's text, or `None` when there is none to look at ([`Tree::look`] says why).
    pub fn read(&self, rel: &str) -> Option<Rc<String>> {
        match self.look(rel) {
            Read::Text(text) => Some(text),
            Read::NoText | Read::Nothing => None,
        }
    }

    /// The file's text, and what stands there when it has none. Code, a setting or a list with a zero byte or without UTF-8 counts as not
    /// read: whoever reads the same file strictly (git's version of it, another tool) refuses what this check would have passed.
    pub fn look(&self, rel: &str) -> Read {
        if let Some(hit) = self.cache.borrow().get(rel) {
            return hit.clone();
        }
        let found = match &self.memory {
            Some(m) => m.get(rel).map_or(There::No, |t| There::Yes(t.as_bytes().to_vec())),
            None => self.read_disk(rel),
        };
        // What could not be read is not kept: the next check that asks for it could not read it either.
        let seen = match found {
            There::Yes(bytes) if no_text(&bytes) && is_data(rel) => Read::NoText,
            There::Yes(bytes) if bytes.contains(&0) => {
                self.not_read(rel, &std::io::Error::other("a zero byte stands in it, save it as UTF-8 text"));
                return Read::Nothing;
            }
            There::Yes(bytes) => match String::from_utf8(bytes) {
                Ok(text) => Read::Text(Rc::new(text)),
                Err(e) => {
                    self.not_read(rel, &std::io::Error::other(format!("no UTF-8 text, save it as such: {e}")));
                    return Read::Nothing;
                }
            },
            There::No => Read::Nothing,
            There::NotKnown(_) => return Read::Nothing,
        };
        self.cache.borrow_mut().insert(rel.to_string(), seen.clone());
        self.progressed();
        seen
    }
}

fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>, unlisted: &RefCell<Vec<Unread>>) {
    let here = |e: std::io::Error| {
        let at = if prefix.is_empty() { "." } else { prefix };
        let (at, why) = (at.to_string(), e.to_string());
        unlisted.borrow_mut().push(Unread { at, why });
    };
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => return here(e),
    };
    for entry in entries {
        let (entry, kind) = match entry.and_then(|entry| entry.file_type().map(|kind| (entry, kind))) {
            Ok(both) => both,
            Err(e) => {
                here(e);
                continue;
            }
        };
        let name = entry.file_name().to_string_lossy().into_owned();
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
    fn lists_sorted_and_skips_build_output() {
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
        assert!(t.read("missing.rs").is_none());
        assert!(t.listing_complete());
        assert!(t.read_bytes("bad.rs").is_some() && t.listing_complete(), "bytes are no text");
        assert!(t.read("bad.rs").is_none() && !t.listing_complete(), "no UTF-8");
    }

    /// Test data may be anything, and the run goes on without it. Code, a setting or a list is refused: a zero byte would hide it from every check.
    #[test]
    fn data_that_is_no_text_is_passed_over_and_code_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let utf16: Vec<u8> = [0xff, 0xfe]
            .into_iter()
            .chain("a = 1".encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        let rows: [(&str, &[u8], bool); 14] = [
            ("tests/golden/export.txt", &utf16, true),
            ("tests/fixtures/app.reg", &utf16, true),
            ("tests/fixtures/odd.json", b"{}\0", true),
            ("docs/page.snap", b"\xfe\xff", true),
            ("samples/SQL01/ERRORLOG", &utf16, true),
            ("tests/fixtures/Dockerfile", b"FROM x\0", false),
            ("tests/golden/dev", b"#!/bin/sh\0", false),
            ("samples/latin.txt", b"caf\xe9", false),
            ("src/lib.rs", b"fn a() {}\0", false),
            ("tests/fixtures/run.PS1", &utf16, false),
            ("tests/fixtures/sample.toml", b"a = 1\0", false),
            (".gitea/workflows/ci.yml", &utf16, false),
            ("conformance/list.json", b"{}\0", false),
            ("inputs.txt", b"a\0", false),
        ];
        for (rel, bytes, passes) in rows {
            let at = d.path().join(rel);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, bytes).unwrap();
            let t = Tree::open(d.path());
            assert!(t.read(rel).is_none(), "{rel}");
            assert_eq!(matches!(t.look(rel), Read::NoText), passes, "{rel}");
            assert_eq!(t.listing_complete(), passes, "{rel}: {:?}", t.unlisted());
        }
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
        let d = tempfile::tempdir().unwrap();
        let sub = d.path().join("locked");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join("a.rs"), "x").unwrap();
        let shut = paddock_testkit::shut_folder(&sub, 0o000);
        let readable_anyway = std::fs::read_dir(&sub).is_ok(); // root ignores the mode (CI containers)
        let t = Tree::open(d.path());
        let complete = t.listing_complete();
        let unlisted = t.unlisted();
        drop(shut);
        assert_eq!(
            complete, readable_anyway,
            "the locked folder must make the listing incomplete unless it can be read"
        );
        assert_eq!(unlisted.len(), usize::from(!readable_anyway));
        assert!(unlisted.iter().all(|u| u.at == "locked"), "{unlisted:?}");
    }

    /// A folder where a check reads a file: "it is not there" would let the check pass.
    #[test]
    fn what_is_there_and_cannot_be_read_makes_the_tree_incomplete() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("a.rs")).unwrap();
        let t = Tree::open(d.path());
        assert!(t.read("none.rs").is_none() && t.read_bytes("none.png").is_none());
        assert!(t.listing_complete(), "a file that isn't there");
        assert!(t.read("a.rs").is_none());
        let unread = t.unlisted();
        assert!(unread.len() == 1 && unread[0].at == "a.rs", "{unread:?}");
        let t = Tree::open(d.path());
        assert!(t.read_bytes("a.rs").is_none() && !t.listing_complete());
    }

    #[test]
    fn an_in_memory_tree_lists_and_reads() {
        let t = Tree::in_memory(&[("b.rs", "b"), ("a/x.rs", "x")]);
        assert_eq!(*t.files(), vec!["a/x.rs", "b.rs"]);
        assert_eq!(t.read("b.rs").unwrap().as_str(), "b");
        assert!(t.listing_complete());
    }
}

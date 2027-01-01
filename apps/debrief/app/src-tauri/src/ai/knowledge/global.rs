//! The global knowledge files (ADR 0029): `<config>/ai/knowledge/`, one `<id>.md` per file and `index.json`
//! (versioned: names, order, enabled flags). Reading never fails: a missing or damaged index is rebuilt from the `.md`
//! files found. When something is there that can't be used (an index from a newer Debrief, a folder, the index or a
//! listed file that can't be read), what can be read is used and nothing is changed here: [`GlobalKnowledge::read_only`]
//! says why. Every change is written (text first, then the index, each atomically) before it is visible, and the text of
//! a new file never over one that is there.

use crate::config_store::write_atomic;
use crate::sync::lock;
use debrief_ai::knowledge::{check_id, KnowledgeChange, KnowledgeFile, KnowledgeSet, MAX_FILES, MAX_FILE_BYTES};
use debrief_ai::{AiError, Result};
use paddock_env::{there, There};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const INDEX_FILE: &str = "index.json";
pub const INDEX_VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
struct Index {
    version: u32,
    #[serde(default)]
    files: Vec<Entry>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Entry {
    id: String,
    name: String,
    #[serde(default = "yes")]
    enabled: bool,
}

fn yes() -> bool {
    true
}

struct State {
    set: Arc<KnowledgeSet>,
    warnings: Vec<String>,
    /// Something is there that can't be used: why nothing is written here, and what to do.
    read_only: Option<String>,
}

/// The global knowledge files. Without a folder (tests, no configuration folder) they live in memory only.
pub struct GlobalKnowledge {
    dir: Option<PathBuf>,
    state: Mutex<State>,
}

impl GlobalKnowledge {
    /// Reads the folder (never fails; problems become warnings).
    pub fn open(dir: Option<PathBuf>) -> GlobalKnowledge {
        let state = match &dir {
            Some(d) => load(d),
            None => State {
                set: Arc::default(),
                warnings: vec![],
                read_only: None,
            },
        };
        for w in &state.warnings {
            log::warn!("AI knowledge: {w}");
        }
        GlobalKnowledge {
            dir,
            state: Mutex::new(state),
        }
    }

    /// The files as they are now (cheap: shared).
    pub fn snapshot(&self) -> Arc<KnowledgeSet> {
        lock(&self.state).set.clone()
    }

    pub fn warnings(&self) -> Vec<String> {
        lock(&self.state).warnings.clone()
    }

    /// Why nothing can be changed here, and what to do.
    pub fn read_only(&self) -> Option<String> {
        lock(&self.state).read_only.clone()
    }

    pub fn add(&self, name: &str, text: &str) -> Result<KnowledgeFile> {
        self.change(|set| set.add(name, text).cloned(), Does::Add)
    }

    pub fn update(&self, id: &str, change: &KnowledgeChange) -> Result<KnowledgeFile> {
        self.change(|set| set.update(id, change).cloned(), Does::Update)
    }

    pub fn remove(&self, id: &str) -> Result<KnowledgeFile> {
        check_id(id)?;
        self.change(|set| set.remove(id), Does::Remove)
    }

    /// Applies `f` to a copy, writes the result and only then makes it current.
    fn change(&self, f: impl FnOnce(&mut KnowledgeSet) -> Result<KnowledgeFile>, does: Does) -> Result<KnowledgeFile> {
        let mut st = lock(&self.state);
        if let Some(why) = &st.read_only {
            return Err(AiError::Refused(why.clone()));
        }
        let mut next = (*st.set).clone();
        let file = f(&mut next)?;
        if let Some(dir) = &self.dir {
            let path = dir.join(format!("{}.md", file.id));
            match does {
                Does::Add => write_new(&path, &file.text),
                Does::Update => write_atomic(&path, file.text.as_bytes()),
                Does::Remove => Ok(()),
            }
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::AlreadyExists => AiError::Io(format!(
                    "the knowledge file was not saved: {} is there already and not in the list. Move it away, then try again",
                    path.display()
                )),
                _ => AiError::Io(format!("cannot save the knowledge file: {e}")),
            })?;
            save_index(dir, &next)?;
            if matches!(does, Does::Remove) {
                // It is off the list. What stays is never written over, and a new file of that name is refused with its path.
                if let Err(e) = std::fs::remove_file(&path) {
                    log::warn!("AI knowledge: {} stays: {e}", path.display());
                }
            }
        }
        st.set = Arc::new(next);
        Ok(file)
    }
}

/// What a change does with the file on the disk.
#[derive(Clone, Copy)]
enum Does {
    Add,
    Update,
    Remove,
}

/// Writes a file that must not be there yet: the system refuses it when a file of that name is, whatever this list knows of it.
fn write_new(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut file = std::fs::File::create_new(path)?;
    let written = file.write_all(text.as_bytes()).and_then(|()| file.sync_all());
    drop(file);
    if written.is_err() {
        // Half a text, made just now: nobody has it yet, and it would only be in the way.
        if let Err(e) = std::fs::remove_file(path) {
            log::warn!("AI knowledge: the unfinished {} stays: {e}", path.display());
        }
    }
    written
}

fn save_index(dir: &Path, set: &KnowledgeSet) -> Result<()> {
    let index = Index {
        version: INDEX_VERSION,
        files: set
            .files()
            .iter()
            .map(|f| Entry {
                id: f.id.clone(),
                name: f.name.clone(),
                enabled: f.enabled,
            })
            .collect(),
    };
    let json = serde_json::to_vec_pretty(&index).map_err(|e| AiError::Io(e.to_string()))?;
    write_atomic(&dir.join(INDEX_FILE), &json).map_err(|e| AiError::Io(format!("cannot save the knowledge index: {e}")))
}

/// The text of `<dir>/<id>.md`. None: there is no such file. The error says why it can't be used.
fn read_text(dir: &Path, id: &str) -> std::result::Result<Option<String>, String> {
    use std::io::Read as _;
    let file = match there(std::fs::File::open(dir.join(format!("{id}.md")))) {
        There::Yes(file) => file,
        There::No => return Ok(None),
        There::NotKnown(e) => return Err(e.to_string()),
    };
    let mut bytes = Vec::new();
    let most = MAX_FILE_BYTES as u64;
    file.take(most + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > most {
        return Err(format!("larger than {} KiB", MAX_FILE_BYTES / 1024));
    }
    String::from_utf8(bytes).map(Some).map_err(|_| "not UTF-8 text".to_string())
}

/// The way out of something that can't be used: nothing is written until it can be.
fn until_repaired(what: &str, why: &str) -> String {
    format!(
        "{what} can't be used ({why}). The knowledge files can't be changed until you repair it or move it away and start Debrief again."
    )
}

/// What a look at the folder found out beside the files.
#[derive(Default)]
struct Trouble {
    warnings: Vec<String>,
    read_only: Option<String>,
}

impl Trouble {
    /// Something is there and can't be used, so nothing is written: the first reason is the one that a change is refused with.
    fn stays(&mut self, why: String) {
        self.warnings.push(why.clone());
        self.read_only.get_or_insert(why);
    }

    fn rebuilt(&mut self, dir: &Path) -> Vec<Entry> {
        rebuild(dir).unwrap_or_else(|e| {
            self.stays(until_repaired(&format!("The folder {}", dir.display()), &e.to_string()));
            vec![]
        })
    }
}

fn load(dir: &Path) -> State {
    let mut trouble = Trouble::default();
    let index = dir.join(INDEX_FILE);
    let entries = match there(std::fs::read(&index)) {
        There::Yes(bytes) => match serde_json::from_slice::<Index>(&bytes) {
            Ok(i) if i.version <= INDEX_VERSION => i.files,
            Ok(i) => {
                let why = "The knowledge files were saved by a newer Debrief: they are used but cannot be changed here. Update Debrief.";
                trouble.stays(why.into());
                i.files
            }
            Err(_) => {
                let damaged = "The list of knowledge files was damaged; it was rebuilt from the files in the folder.";
                trouble.warnings.push(damaged.into());
                trouble.rebuilt(dir)
            }
        },
        There::No => trouble.rebuilt(dir),
        There::NotKnown(e) => {
            trouble.stays(until_repaired(&format!("The list {}", index.display()), &e.to_string()));
            vec![]
        }
    };
    let mut files = Vec::new();
    for e in entries {
        if check_id(&e.id).is_err() {
            continue;
        }
        let name = format!("The knowledge file \"{}\" ({}.md)", e.name, e.id);
        let file = match read_text(dir, &e.id) {
            Ok(Some(text)) => KnowledgeFile::new(&e.id, &e.name, e.enabled, &text).map_err(|why| why.to_string()),
            Ok(None) => {
                trouble.warnings.push(format!("{name} is no longer there."));
                continue;
            }
            Err(why) => Err(why),
        };
        match file {
            Ok(f) => files.push(f),
            Err(why) => trouble.stays(until_repaired(&name, &why)),
        }
    }
    State {
        set: Arc::new(KnowledgeSet::from_files(files)),
        warnings: trouble.warnings,
        read_only: trouble.read_only,
    }
}

/// Entries for the `<id>.md` files of the folder (enabled, named after the file), in id order. A folder that isn't there has none.
fn rebuild(dir: &Path) -> std::io::Result<Vec<Entry>> {
    let found = match there(std::fs::read_dir(dir)) {
        There::Yes(found) => found.collect::<std::io::Result<Vec<_>>>()?,
        There::No => return Ok(vec![]),
        There::NotKnown(e) => return Err(e),
    };
    let mut ids: Vec<(u32, String)> = found
        .iter()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let id = name.strip_suffix(".md")?.to_string();
            // Other files than ours have no such name.
            let n = check_id(&id).ok()?[1..].parse().ok()?;
            Some((n, id))
        })
        .collect();
    ids.sort();
    Ok(ids
        .into_iter()
        .take(MAX_FILES)
        .map(|(_, id)| Entry {
            name: id.clone(),
            id,
            enabled: true,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn dir(tag: &str) -> (TempDir, PathBuf) {
        let t = TempDir::new(&format!("knowledge-{tag}"));
        let d = t.0.join("knowledge");
        (t, d)
    }

    #[test]
    fn files_are_written_and_read_back() {
        let (_t, d) = dir("round-trip");
        let g = GlobalKnowledge::open(Some(d.clone()));
        assert!(g.snapshot().files().is_empty() && g.warnings().is_empty());
        let a = g.add("Glossary", "ACME-GW: the payment gateway").unwrap();
        g.add("Environments", "PROD: eu-west").unwrap();
        g.update(
            &a.id,
            &KnowledgeChange {
                enabled: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
        g.remove("k2").unwrap();
        assert!(!d.join("k2.md").exists());
        let back = GlobalKnowledge::open(Some(d.clone()));
        assert_eq!(back.snapshot(), g.snapshot());
        assert_eq!(back.snapshot().files()[0].text, "ACME-GW: the payment gateway");
        assert!(!back.snapshot().files()[0].enabled);
        assert_eq!(std::fs::read_to_string(d.join("k1.md")).unwrap(), "ACME-GW: the payment gateway");
        assert!(matches!(g.remove("../x"), Err(AiError::Invalid(_))));
    }

    #[test]
    fn a_damaged_index_is_rebuilt_from_the_files() {
        let (_t, d) = dir("damaged");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("k2.md"), "two").unwrap();
        std::fs::write(d.join("k1.md"), "one").unwrap();
        std::fs::write(d.join("notes.md"), "not ours").unwrap();
        std::fs::write(d.join(INDEX_FILE), "{ broken").unwrap();
        let g = GlobalKnowledge::open(Some(d.clone()));
        let s = g.snapshot();
        assert_eq!(
            s.files().iter().map(|f| (f.name.as_str(), f.text.as_str())).collect::<Vec<_>>(),
            [("k1", "one"), ("k2", "two")]
        );
        assert!(g.warnings()[0].contains("rebuilt"));
        // A missing index is rebuilt silently.
        std::fs::remove_file(d.join(INDEX_FILE)).unwrap();
        let g = GlobalKnowledge::open(Some(d.clone()));
        assert_eq!((g.snapshot().files().len(), g.warnings().len()), (2, 0));
        // The next change writes a good index again.
        g.add("New", "three").unwrap();
        assert!(GlobalKnowledge::open(Some(d)).warnings().is_empty());
    }

    #[test]
    fn a_listed_file_that_is_missing_or_cannot_be_used_is_named() {
        let (_t, d) = dir("skipped");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("k2.md"), "x".repeat(MAX_FILE_BYTES + 1)).unwrap();
        std::fs::write(d.join("k3.md"), [0xff, 0xfe, 0x00]).unwrap();
        std::fs::write(d.join("k4.md"), "ok").unwrap();
        let index = r#"{"version": 1, "files": [
            {"id": "k1", "name": "Missing"}, {"id": "k2", "name": "Huge"}, {"id": "k3", "name": "Binary"},
            {"id": "../../etc/passwd", "name": "Escape"}, {"id": "k4", "name": ""}]}"#;
        std::fs::write(d.join(INDEX_FILE), index).unwrap();
        let g = GlobalKnowledge::open(Some(d));
        assert!(g.snapshot().files().is_empty());
        let w = g.warnings().join("\n");
        for part in [
            "\"Missing\" (k1.md) is no longer there",
            "\"Huge\" (k2.md) can't be used (larger than 64 KiB)",
            "\"Binary\" (k3.md) can't be used (not UTF-8 text)",
            "\"\" (k4.md) can't be used",
        ] {
            assert!(w.contains(part), "{part}: {w}");
        }
        assert!(!w.contains("Escape"), "unsafe ids are ignored");
    }

    #[test]
    fn a_newer_index_is_used_but_never_rewritten() {
        let (_t, d) = dir("newer");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("k1.md"), "fact").unwrap();
        let index = r#"{"version": 9, "files": [{"id": "k1", "name": "Future", "enabled": true, "extra": 1}]}"#;
        std::fs::write(d.join(INDEX_FILE), index).unwrap();
        let g = GlobalKnowledge::open(Some(d.clone()));
        assert!(g.read_only().unwrap().contains("newer") && g.warnings()[0].contains("newer"));
        assert_eq!(g.snapshot().files()[0].text, "fact");
        assert!(matches!(g.add("x", ""), Err(AiError::Refused(_))));
        assert_eq!(std::fs::read_to_string(d.join(INDEX_FILE)).unwrap(), index);
    }

    /// Everything in the folder, as it lies there.
    fn held(d: &Path) -> Vec<(String, Vec<u8>)> {
        let all = std::fs::read_dir(d).unwrap().map(std::result::Result::unwrap);
        let files = all.filter(|e| e.path().is_file());
        let mut all: Vec<_> = files
            .map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).unwrap()))
            .collect();
        all.sort();
        all
    }

    #[test]
    fn nothing_changes_while_something_there_cannot_be_used() {
        let index = r#"{"version": 1, "files": [{"id": "k1", "name": "Notes", "enabled": false}, {"id": "k2", "name": "Two"}]}"#;
        // "N" and "o", as an editor saves them in UTF-16.
        let utf16 = [0xff, 0xfe, b'N', 0, b'o', 0];
        for what in ["a text", "a folder for a text", "the list", "the folder"] {
            let (_t, d) = dir("cannot-be-used");
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("k1.md"), "one").unwrap();
            std::fs::write(d.join("k2.md"), "two").unwrap();
            std::fs::write(d.join(INDEX_FILE), index).unwrap();
            // A folder in the place of a file can't be read on any system, and a file can't be listed.
            let (place, of) = match what {
                "a text" => {
                    std::fs::write(d.join("k1.md"), utf16).unwrap();
                    (d.clone(), "\"Notes\" (k1.md)")
                }
                "a folder for a text" => {
                    std::fs::remove_file(d.join("k1.md")).unwrap();
                    std::fs::create_dir(d.join("k1.md")).unwrap();
                    (d.clone(), "\"Notes\" (k1.md)")
                }
                "the list" => {
                    std::fs::remove_file(d.join(INDEX_FILE)).unwrap();
                    std::fs::create_dir(d.join(INDEX_FILE)).unwrap();
                    (d.clone(), INDEX_FILE)
                }
                _ => (d.join("k2.md"), "k2.md"),
            };
            let before = held(&d);
            let g = GlobalKnowledge::open(Some(place));
            let why = g.read_only().unwrap_or_else(|| panic!("{what}"));
            assert!(why.contains(of) && why.contains("repair it or move it away"), "{what}: {why}");
            let refused = |r: Result<KnowledgeFile>| matches!(r, Err(AiError::Refused(said)) if said == why);
            assert!(refused(g.add("New", "three")), "{what}");
            assert!(refused(g.update("k2", &KnowledgeChange::default())), "{what}");
            assert!(refused(g.remove("k2")), "{what}");
            assert_eq!(held(&d), before, "{what}");
        }
    }

    #[test]
    fn a_new_text_is_never_written_over_a_file_that_the_list_does_not_know() {
        let (_t, d) = dir("not-listed");
        let g = GlobalKnowledge::open(Some(d.clone()));
        g.add("Glossary", "mine").unwrap();
        g.remove("k1").unwrap();
        // Put there by somebody else, after the folder was read.
        std::fs::write(d.join("k1.md"), "theirs").unwrap();
        let before = held(&d);
        let why = g.add("New", "x").unwrap_err().to_string();
        assert!(why.contains("k1.md is there already") && why.contains("Move it away"), "{why}");
        assert_eq!(held(&d), before);
        assert!(g.snapshot().files().is_empty());
        std::fs::remove_file(d.join("k1.md")).unwrap();
        assert_eq!(g.add("New", "x").unwrap().id, "k1");
    }

    #[test]
    fn a_folder_that_cannot_be_written_keeps_the_files_as_they_were() {
        let (t, _) = dir("unwritable");
        // The "folder" is a file: nothing can be created in it.
        let blocker = t.0.join("blocker");
        std::fs::write(&blocker, "").unwrap();
        let g = GlobalKnowledge::open(Some(blocker.clone()));
        assert!(g.snapshot().files().is_empty());
        assert!(matches!(g.add("Glossary", "x"), Err(AiError::Refused(_))));
        assert!(g.snapshot().files().is_empty());
        // In memory only (no folder): changes work and are not written anywhere.
        let m = GlobalKnowledge::open(None);
        m.add("Glossary", "x").unwrap();
        assert_eq!(m.snapshot().files().len(), 1);
    }
}

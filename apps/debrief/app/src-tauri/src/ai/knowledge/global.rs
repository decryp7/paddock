//! The global knowledge files (ADR 0029): `<config>/ai/knowledge/`, one `<id>.md` per file and `index.json`, a
//! [`VersionedFile`] with their names, order and enabled flags. Reading never fails: a damaged list gives the one of the
//! save before it, and without one the list is made again from the `.md` files. Whether the user had switched those off
//! isn't known then, so they come back switched off. When something is there that can't be used (a list from a newer
//! Debrief, a folder, the list or a listed file that can't be read), what can be read is used and nothing is changed here:
//! [`GlobalKnowledge::read_only`] says why. Every change is written before it is visible, and the text of a new file never
//! over one that is there.
use crate::config_store::write_atomic;
use crate::sync::lock;
use debrief_ai::knowledge::{check_id, KnowledgeChange, KnowledgeFile, KnowledgeSet, MAX_FILES, MAX_FILE_BYTES};
use debrief_ai::{AiError, Result};
use paddock_env::{there, Problem, There, VersionedFile};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const INDEX_FILE: &str = "index.json";
pub const INDEX_VERSION: u32 = 1;

#[derive(Debug, Default, Serialize, Deserialize)]
struct Index {
    /// None: there is no list, so it is made from the files of the folder.
    #[serde(default)]
    files: Option<Vec<Entry>>,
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

/// The folder, and the list in it that was read: that one doesn't write over what it could not use.
struct Folder {
    dir: PathBuf,
    list: VersionedFile<Index>,
}

impl Folder {
    fn new(dir: PathBuf) -> Folder {
        let list = VersionedFile::new(dir.join(INDEX_FILE), INDEX_VERSION);
        Folder { dir, list }
    }

    fn text(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.md"))
    }

    fn save_list(&self, set: &KnowledgeSet) -> Result<()> {
        let entry = |f: &KnowledgeFile| Entry {
            id: f.id.clone(),
            name: f.name.clone(),
            enabled: f.enabled,
        };
        let files = Some(set.files().iter().map(entry).collect());
        let saved = self.list.save(&Index { files });
        saved.map_err(|e| AiError::Io(format!("cannot save the list of knowledge files: {e}")))
    }
}

struct State {
    set: Arc<KnowledgeSet>,
    warnings: Vec<String>,
    /// Something is there that can't be used: why nothing is written here, and what to do.
    read_only: Option<String>,
}

/// The global knowledge files. Without a folder (tests, no configuration folder) they live in memory only.
pub struct GlobalKnowledge {
    folder: Option<Folder>,
    state: Mutex<State>,
}

impl GlobalKnowledge {
    /// Reads the folder (never fails; problems become warnings).
    pub fn open(dir: Option<PathBuf>) -> GlobalKnowledge {
        let folder = dir.map(Folder::new);
        let state = match &folder {
            Some(f) => load(f),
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
            folder,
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
        let does = if change.text.is_some() { Does::Text } else { Does::List };
        self.change(|set| set.update(id, change).cloned(), does)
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
        if let Some(folder) = &self.folder {
            let path = folder.text(&file.id);
            match does {
                Does::Add => write_new(&path, &file.text).map_err(|e| match e.kind() {
                    std::io::ErrorKind::AlreadyExists => AiError::Io(format!(
                        "the knowledge file was not saved: {} is there already and not in the list. Move it away, then try again",
                        path.display()
                    )),
                    _ => AiError::Io(format!("cannot save the knowledge file: {e}")),
                })?,
                Does::Text => {
                    write_atomic(&path, file.text.as_bytes()).map_err(|e| AiError::Io(format!("cannot save the knowledge file: {e}")))?;
                }
                // The file first: one that stays without being on the list would be in the way of the next new one.
                Does::Remove => match there(paddock_env::remove_file(&path)) {
                    There::Yes(()) | There::No => {}
                    There::NotKnown(e) => {
                        return Err(AiError::Io(format!(
                            "the knowledge file was not removed: {} can't be deleted ({e}). Close other programs that have it open, then \
                             try again",
                            path.display()
                        )))
                    }
                },
                Does::List => {}
            }
            if let Err(e) = folder.save_list(&next) {
                if matches!(does, Does::Add) {
                    // Made just now, and not on the list: it would be in the way of the next try.
                    discard(&path);
                }
                return Err(e);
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
    /// The text is another one.
    Text,
    /// Only the name or the switch: the text stays as it lies there, also when another program changed it.
    List,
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
        discard(path);
    }
    written
}

/// Takes away a file that this change has just made.
fn discard(path: &Path) {
    if let Err(e) = paddock_env::remove_file(path) {
        log::warn!(
            "AI knowledge: {} was not saved completely, and this file of it stays: {e}",
            path.display()
        );
    }
}

/// The text of a file. None: there is no such file. The error says why it can't be used.
fn read_text(path: &Path) -> std::result::Result<Option<String>, String> {
    use std::io::Read as _;
    let file = match there(std::fs::File::open(path)) {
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

    /// The files of the folder that are not in `listed`, switched off: whether the user had switched them off isn't known.
    fn unlisted(&mut self, dir: &Path, listed: &[Entry]) -> Vec<Entry> {
        let mut found = found_in(dir).unwrap_or_else(|e| {
            self.stays(until_repaired(&format!("The folder {}", dir.display()), &e.to_string()));
            vec![]
        });
        found.retain(|f| listed.iter().all(|l| l.id != f.id));
        if found.len() > MAX_FILES {
            self.warnings.push(format!(
                "{} more files in {} are not in the list of knowledge files and are not used.",
                found.len() - MAX_FILES,
                dir.display()
            ));
            found.truncate(MAX_FILES);
        }
        found
    }
}

/// The list of a newer Debrief, as far as this one understands it. It is only looked at: nothing is written then.
fn newer_list(path: &Path) -> Vec<Entry> {
    let read = std::fs::read(path).map_err(|e| e.to_string());
    let list = read.and_then(|bytes| serde_json::from_slice::<Index>(&bytes).map_err(|e| e.to_string()));
    match list {
        Ok(list) => list.files.unwrap_or_default(),
        Err(why) => {
            log::warn!("AI knowledge: the newer list is not understood, so no file is used: {why}");
            vec![]
        }
    }
}

/// A file of the folder as it can be used. None: it is no longer there.
fn usable(folder: &Folder, e: &Entry) -> std::result::Result<Option<KnowledgeFile>, String> {
    let Some(text) = read_text(&folder.text(&e.id))? else {
        return Ok(None);
    };
    KnowledgeFile::new(&e.id, &e.name, e.enabled, &text)
        .map(Some)
        .map_err(|why| why.to_string())
}

fn load(folder: &Folder) -> State {
    let dir = &folder.dir;
    let mut trouble = Trouble::default();
    let list = folder.list.load();
    // What the list was, when there is none to use.
    let mut was = None;
    let listed = match (list.problem, list.value.files) {
        (None, Some(files)) => files,
        (None, None) => {
            was = Some("missing");
            vec![]
        }
        (Some(Problem::Damaged { reason, .. }), None) => {
            log::warn!("AI knowledge: the list is damaged: {reason}");
            was = Some("damaged");
            vec![]
        }
        (Some(Problem::Damaged { reason, .. }), Some(files)) => {
            log::warn!("AI knowledge: the list is damaged, the one before it is used: {reason}");
            trouble.warnings.push(
                "The list of knowledge files was damaged, so the one before your last change is used. Check which files are switched on."
                    .into(),
            );
            files
        }
        (Some(Problem::Newer { .. } | Problem::MissingMigration { .. }), _) => {
            let why = "The knowledge files were saved by a newer Debrief: they are used but cannot be changed here. Update Debrief.";
            trouble.stays(why.into());
            newer_list(folder.list.path())
        }
        (Some(Problem::Unreadable { reason }), _) => {
            trouble.stays(until_repaired(&format!("The list {}", folder.list.path().display()), &reason));
            vec![]
        }
    };
    // Passed over, they would be in the way of the next new file.
    let unlisted = if trouble.read_only.is_none() {
        trouble.unlisted(dir, &listed)
    } else {
        vec![]
    };
    let mut files = Vec::new();
    for e in listed {
        if check_id(&e.id).is_err() {
            continue;
        }
        let name = format!("The knowledge file \"{}\" ({}.md)", e.name, e.id);
        match usable(folder, &e) {
            Ok(Some(f)) => files.push(f),
            Ok(None) => trouble.warnings.push(format!("{name} is no longer there.")),
            Err(why) => trouble.stays(until_repaired(&name, &why)),
        }
    }
    if let Some(was) = was.filter(|_| !unlisted.is_empty()) {
        trouble.warnings.push(format!(
            "The list of knowledge files was {was}, so it was made again from the files in the folder. Their names are lost and they are \
             switched off: switch on those that the AI may read."
        ));
    }
    let mut added = Vec::new();
    for e in unlisted {
        // It was never used, so it keeps nobody from changing the others.
        let left = |why: &str| format!("{}.md is not in the list of knowledge files and is not used ({why}).", e.id);
        match usable(folder, &e) {
            Ok(Some(_)) if files.len() >= MAX_FILES => trouble.warnings.push(left("the list is full")),
            Ok(Some(f)) => {
                files.push(f);
                added.push(e.id);
            }
            Ok(None) => {}
            Err(why) => trouble.warnings.push(left(&why)),
        }
    }
    if was.is_none() && !added.is_empty() {
        trouble.warnings.push(format!(
            "The list of knowledge files doesn't name every file in the folder. These were added, switched off: {}.",
            added.join(", ")
        ));
    }
    // The list made here is not saved: the user's next change does that.
    State {
        set: Arc::new(KnowledgeSet::from_files(files)),
        warnings: trouble.warnings,
        read_only: trouble.read_only,
    }
}

/// Entries for the `<id>.md` files of the folder (switched off, named after the file), in id order. A folder that isn't there has none.
fn found_in(dir: &Path) -> std::io::Result<Vec<Entry>> {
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
        .map(|(_, id)| Entry {
            name: id.clone(),
            id,
            enabled: false,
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
        let off = |g: &GlobalKnowledge| g.snapshot().files().iter().all(|f| !f.enabled);
        assert!(off(&g) && g.warnings()[0].contains("was damaged") && g.warnings()[0].contains("switched off"));
        // The next start has no list any more: whether the files were switched off is not known then either.
        assert!(!d.join(INDEX_FILE).is_file());
        let g = GlobalKnowledge::open(Some(d.clone()));
        assert!(off(&g) && g.snapshot().files().len() == 2 && g.warnings()[0].contains("was missing"));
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

    #[test]
    fn a_newer_list_of_another_shape_is_never_written_over() {
        let (_t, d) = dir("newer-shape");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("k1.md"), "fact").unwrap();
        let list = r#"{"version": 9, "files": {}}"#;
        std::fs::write(d.join(INDEX_FILE), list).unwrap();
        let g = GlobalKnowledge::open(Some(d.clone()));
        assert!(g.read_only().unwrap().contains("newer") && g.snapshot().files().is_empty());
        assert!(matches!(g.add("x", ""), Err(AiError::Refused(_))));
        assert_eq!(std::fs::read_to_string(d.join(INDEX_FILE)).unwrap(), list);
    }

    #[test]
    fn a_damaged_list_gives_the_names_and_switches_of_the_save_before_it() {
        let (_t, d) = dir("cut-off");
        let g = GlobalKnowledge::open(Some(d.clone()));
        let (one, off) = (
            g.add("Glossary", "one").unwrap(),
            KnowledgeChange {
                enabled: Some(false),
                ..Default::default()
            },
        );
        g.update(&one.id, &off).unwrap();
        g.add("Later", "two").unwrap();
        let whole = std::fs::read(d.join(INDEX_FILE)).unwrap();
        std::fs::write(d.join(INDEX_FILE), &whole[..whole.len() / 2]).unwrap();
        let g = GlobalKnowledge::open(Some(d.clone()));
        let seen =
            |g: &GlobalKnowledge| -> Vec<(String, bool)> { g.snapshot().files().iter().map(|f| (f.name.clone(), f.enabled)).collect() };
        // The list before it doesn't know the last one: nobody knows whether the user had switched it off.
        let expected = vec![("Glossary".to_string(), false), ("k2".to_string(), false)];
        assert_eq!(seen(&g), expected);
        let w = g.warnings().join("\n");
        assert!(
            w.contains("Check which files are switched on") && w.contains("switched off: k2"),
            "{w}"
        );
        // The next start finds the same, and the first change puts it on the list.
        let again = GlobalKnowledge::open(Some(d.clone()));
        assert_eq!(seen(&again), expected);
        again.add("New", "three").unwrap();
        assert!(GlobalKnowledge::open(Some(d)).warnings().is_empty());
    }

    #[test]
    fn a_file_that_a_good_list_does_not_name_is_added_switched_off() {
        let (_t, d) = dir("not-named");
        GlobalKnowledge::open(Some(d.clone())).add("Glossary", "one").unwrap();
        std::fs::write(d.join("k2.md"), "two").unwrap();
        let g = GlobalKnowledge::open(Some(d.clone()));
        let seen =
            |g: &GlobalKnowledge| -> Vec<(String, bool)> { g.snapshot().files().iter().map(|f| (f.name.clone(), f.enabled)).collect() };
        let expected = vec![("Glossary".to_string(), true), ("k2".to_string(), false)];
        assert_eq!(seen(&g), expected);
        assert!(g.warnings()[0].contains("switched off: k2"), "{:?}", g.warnings());
        assert_eq!(g.add("New", "three").unwrap().id, "k3");
        assert!(GlobalKnowledge::open(Some(d)).warnings().is_empty());
    }

    #[test]
    fn a_file_that_no_list_names_and_that_cannot_be_used_is_only_named() {
        let (_t, d) = dir("not-usable");
        GlobalKnowledge::open(Some(d.clone())).add("Glossary", "one").unwrap();
        std::fs::write(d.join("k8.md"), [0xff, 0xfe, 0x00]).unwrap();
        std::fs::create_dir(d.join("k9.md")).unwrap();
        let g = GlobalKnowledge::open(Some(d.clone()));
        assert_eq!((g.read_only(), g.snapshot().files().len()), (None, 1));
        let w = g.warnings().join("\n");
        assert!(
            w.contains("k8.md is not in the list") && w.contains("not UTF-8 text") && w.contains("k9.md is not in the list"),
            "{w}"
        );
        g.add("New", "two").unwrap();
        assert!(d.join("k8.md").is_file() && d.join("k9.md").is_dir());
    }

    #[test]
    fn a_damaged_list_is_told_also_when_no_file_can_be_used() {
        let (_t, d) = dir("nothing-usable");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("k1.md"), [0xff, 0xfe, 0x00]).unwrap();
        std::fs::write(d.join(INDEX_FILE), "{ broken").unwrap();
        let w = GlobalKnowledge::open(Some(d)).warnings();
        assert!(w[0].contains("was damaged") && w[1].contains("k1.md is not in the list"), "{w:?}");
    }

    #[test]
    fn a_full_list_says_which_file_has_no_place() {
        let (_t, d) = dir("full");
        let g = GlobalKnowledge::open(Some(d.clone()));
        for n in 1..=MAX_FILES {
            g.add(&format!("File {n}"), "x").unwrap();
        }
        let more = format!("k{}", MAX_FILES + 1);
        std::fs::write(d.join(format!("{more}.md")), "y").unwrap();
        let g = GlobalKnowledge::open(Some(d));
        assert_eq!(g.snapshot().files().len(), MAX_FILES);
        assert_eq!(
            g.warnings(),
            [format!(
                "{more}.md is not in the list of knowledge files and is not used (the list is full)."
            )]
        );
    }

    #[test]
    fn a_failed_save_of_the_list_leaves_no_text_in_the_way_of_the_next_try() {
        let (_t, d) = dir("list-fails");
        let g = GlobalKnowledge::open(Some(d.clone()));
        std::fs::create_dir_all(d.join(INDEX_FILE)).unwrap();
        assert!(matches!(g.add("Glossary", "one"), Err(AiError::Io(_))));
        assert!(held(&d).is_empty() && g.snapshot().files().is_empty());
        std::fs::remove_dir(d.join(INDEX_FILE)).unwrap();
        assert_eq!(g.add("Glossary", "one").unwrap().id, "k1");
    }

    #[test]
    fn a_file_that_cannot_be_deleted_stays_on_the_list() {
        let (_t, d) = dir("delete-fails");
        let g = GlobalKnowledge::open(Some(d.clone()));
        g.add("Glossary", "one").unwrap();
        // A folder in its place can't be deleted as a file on any system.
        std::fs::remove_file(d.join("k1.md")).unwrap();
        std::fs::create_dir(d.join("k1.md")).unwrap();
        let why = g.remove("k1").unwrap_err().to_string();
        assert!(why.contains("k1.md can't be deleted") && why.contains("try again"), "{why}");
        assert_eq!(g.snapshot().files().len(), 1);
        std::fs::remove_dir(d.join("k1.md")).unwrap();
        g.remove("k1").unwrap();
        assert!(g.snapshot().files().is_empty());
    }

    /// Only Windows refuses this; elsewhere an open file can be deleted.
    #[cfg(windows)]
    #[test]
    fn a_file_that_another_program_has_open_is_not_removed_until_it_is_closed() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let (_t, d) = dir("delete-open");
        let g = GlobalKnowledge::open(Some(d.clone()));
        g.add("Glossary", "one").unwrap();
        let open = std::fs::OpenOptions::new().read(true).share_mode(0).open(d.join("k1.md")).unwrap();
        let why = g.remove("k1").unwrap_err().to_string();
        assert!(why.contains("Close other programs that have it open"), "{why}");
        assert_eq!(g.snapshot().files().len(), 1);
        drop(open);
        g.remove("k1").unwrap();
        assert!(held(&d).iter().all(|(name, _)| name != "k1.md") && g.snapshot().files().is_empty());
    }

    #[test]
    fn a_text_changed_by_another_program_stays_when_only_the_switch_changes() {
        let (_t, d) = dir("edited");
        let g = GlobalKnowledge::open(Some(d.clone()));
        g.add("Glossary", "one").unwrap();
        std::fs::write(d.join("k1.md"), "edited").unwrap();
        let switch = KnowledgeChange {
            enabled: Some(false),
            ..Default::default()
        };
        g.update("k1", &switch).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("k1.md")).unwrap(), "edited");
        let text = KnowledgeChange {
            text: Some("new".into()),
            ..Default::default()
        };
        g.update("k1", &text).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("k1.md")).unwrap(), "new");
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

    /// The folder can be entered and written, only its content can't be listed: what lies in it is not known, not "nothing".
    #[cfg(unix)]
    #[test]
    fn nothing_changes_while_the_folder_cannot_be_listed() {
        for with_list in [true, false] {
            let (_t, d) = dir("cannot-be-listed");
            GlobalKnowledge::open(Some(d.clone())).add("Glossary", "one").unwrap();
            if !with_list {
                std::fs::remove_file(d.join(INDEX_FILE)).unwrap();
            }
            let before = held(&d);
            {
                let _rights = paddock_testkit::shut_folder(&d, 0o300);
                if std::fs::read_dir(&d).is_ok() {
                    paddock_testkit::not_measured!("this user (root) reads what nobody may read");
                }
                let g = GlobalKnowledge::open(Some(d.clone()));
                let why = g.read_only().unwrap_or_else(|| panic!("with a list: {with_list}"));
                assert!(why.contains("The folder"), "{why}");
                assert!(matches!(g.add("New", "two"), Err(AiError::Refused(_))));
            }
            assert_eq!(held(&d), before);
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

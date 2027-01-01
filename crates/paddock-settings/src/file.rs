//! The settings file: `{ "version": 1, "sections": { "<id>": { "<key>": value } } }`, read once at start-up and written
//! atomically after each change.
//!
//! - **Versioned**: [`FORMAT_VERSION`]. A file written by a newer app version is not read (its fields may mean something
//!   else) and is moved aside as `settings.json.v<N>` (`.v<N>.1`, ... when that name is taken), so a downgrade doesn't overwrite it. Five
//!   copies of a kind are kept; when all their names are taken, the next one replaces the last.
//! - **Another form**: a file with other fields than the two above is not damaged, only not ours to read: an older version of the app wrote
//!   it. Nothing is taken over. It means defaults and is kept aside as `settings.json.old-form`.
//!   Today one app meets this: Dyno 1.1.0 wrote such a file where the new Dyno keeps its settings, `%LOCALAPPDATA%\Dyno\settings.json` on
//!   Windows and `~/Library/Application Support/Dyno/settings.json` on macOS (on Linux the folders differ).
//! - **Tolerant**: a missing file means defaults; a damaged one (not JSON, the wrong shape, larger than
//!   [`MAX_FILE_BYTES`]) means defaults too and is kept aside as `settings.json.corrupt` so nothing is lost silently. A file
//!   that can't be read or can't be moved aside stays where it is, and nothing is saved over it ([`Loaded::keep`]). Each
//!   case gives one [`LoadProblem`] for the app to report once. Single values that fail their field's validation are
//!   replaced by the default when the section is registered (`sanitize`), never the whole file.
//! - **Atomic**: written to a temporary file in the same folder, flushed to disk, then renamed over the old one.

use paddock_env::{There, there};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

/// The settings file's usual name in the app's config folder.
pub const FILE_NAME: &str = "settings.json";
/// The format this crate writes and reads.
pub const FORMAT_VERSION: u32 = 1;
/// Largest settings file read; a larger one is not a settings file.
pub const MAX_FILE_BYTES: u64 = 1 << 20;
/// How many copies of a kind are kept beside the file (`.corrupt`, `.corrupt.1`, ...); the last slot is reused.
const MAX_KEPT: u32 = 5;

/// The file's content: raw values per section. Sections nobody registers (a feature that is off in this build) are kept
/// as they are and written back unchanged.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsFile {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub sections: BTreeMap<String, Value>,
}

/// Why the file was not used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LoadProblemKind {
    /// Not a settings file (kept aside as `.corrupt`).
    Damaged,
    /// Written by a newer version of the app (kept aside as `.v<N>`).
    Newer,
    /// Whole, but not in the form that this crate writes: most likely from an older version of the app (kept aside as `.old-form`).
    OtherForm,
    /// It could not be read (permissions, a folder in its place); left where it is.
    Unreadable,
}

/// What went wrong reading the file: the app tells the user once (a notification), and the Settings window shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadProblem {
    pub kind: LoadProblemKind,
    /// For the user: what happened and what was done about it.
    pub message: String,
    /// The name that the file was kept under, if it was moved.
    pub kept_as: Option<String>,
}

/// The file as read: its content (defaults when it could not be used) and the problem, if any.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Loaded {
    pub file: SettingsFile,
    pub problem: Option<LoadProblem>,
    /// Why nothing may be written to the path: a file that was not used still stands there (it can't be read, or it could not be moved
    /// aside), and a save would write over it.
    pub keep: Option<String>,
}

/// Reads the settings file at `path`. Never fails: every problem gives defaults and a [`LoadProblem`].
pub fn load(path: &Path) -> Loaded {
    match read(path) {
        Ok(None) => Loaded::default(),
        Ok(Some(file)) => Loaded {
            file,
            ..Loaded::default()
        },
        Err(Failure::Newer(version)) => unused(
            LoadProblemKind::Newer,
            format!(
                "The settings were written by a newer version of the app (format {version})."
            ),
            keep_aside(path, &format!("v{version}")),
        ),
        Err(Failure::OtherForm(_)) => unused(
            LoadProblemKind::OtherForm,
            "These settings have a form that this version doesn't use, probably from an older version.".into(),
            keep_aside(path, "old-form"),
        ),
        Err(Failure::Damaged(why)) => unused(
            LoadProblemKind::Damaged,
            format!("The settings file could not be read ({why})."),
            keep_aside(path, "corrupt"),
        ),
        Err(Failure::Unreadable(why)) => unused(
            LoadProblemKind::Unreadable,
            "The settings file could not be opened.".into(),
            Err(why),
        ),
    }
}

/// The file at `path` as [`load`] would use it (defaults when there is none), without touching it. `Err` says why it is not used.
pub fn peek(path: &Path) -> Result<SettingsFile, String> {
    match read(path) {
        Ok(None) => Ok(SettingsFile::default()),
        Ok(Some(file)) => Ok(file),
        Err(Failure::Newer(version)) => Err(format!("written by a newer app (format {version})")),
        Err(Failure::OtherForm(field)) => {
            Err(format!("it has another form, with the field \"{field}\""))
        }
        Err(Failure::Damaged(why) | Failure::Unreadable(why)) => Err(why),
    }
}

/// The defaults in place of a file that is not used. `kept` is the name it was moved to, or why it still stands at its path.
fn unused(kind: LoadProblemKind, what: String, kept: Result<String, String>) -> Loaded {
    let done = match &kept {
        Ok(name) => {
            let file = if kind == LoadProblemKind::Damaged {
                "the damaged file"
            } else {
                "the file"
            };
            format!("Defaults are in use; {file} was kept as {name}.")
        }
        Err(why) => format!(
            "Defaults are in use, and changes are not saved, because that would replace the file ({why}). Close the app, repair or \
             move the file and start the app again."
        ),
    };
    Loaded {
        file: SettingsFile::default(),
        problem: Some(LoadProblem {
            kind,
            message: format!("{what} {done}"),
            kept_as: kept.as_ref().ok().cloned(),
        }),
        keep: kept.err(),
    }
}

/// Moves the file to `aside`; the name it has there.
fn moved(path: &Path, aside: &Path) -> Result<String, String> {
    std::fs::rename(path, aside).map_err(|e| format!("it could not be moved aside: {e}"))?;
    Ok(file_name(aside))
}

/// The fields of [`SettingsFile`]. A file with any other has another form.
const FIELDS: [&str; 2] = ["version", "sections"];

enum Failure {
    Damaged(String),
    /// Its format.
    Newer(u64),
    /// A field that is not one of ours.
    OtherForm(String),
    Unreadable(String),
}

/// `Ok(None)` when there is no file.
fn read(path: &Path) -> Result<Option<SettingsFile>, Failure> {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Failure::Unreadable(e.to_string())),
    };
    if !meta.is_file() {
        return Err(Failure::Unreadable("it is not a file".into()));
    }
    let mut bytes = Vec::new();
    let opened = std::fs::File::open(path).map_err(|e| Failure::Unreadable(e.to_string()))?;
    // Bounded read: the size may change between the metadata and the read.
    opened
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Failure::Unreadable(e.to_string()))?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(Failure::Damaged(format!(
            "larger than {} KB",
            MAX_FILE_BYTES / 1024
        )));
    }
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|e| Failure::Damaged(format!("not JSON: {e}")))?;
    let Value::Object(fields) = &value else {
        return Err(Failure::Damaged("not a JSON object".into()));
    };
    // Before the other fields: a newer version may have added some.
    if let Some(version) = fields.get("version").and_then(Value::as_u64)
        && version > u64::from(FORMAT_VERSION)
    {
        return Err(Failure::Newer(version));
    }
    if let Some(field) = fields.keys().find(|f| !FIELDS.contains(&f.as_str())) {
        return Err(Failure::OtherForm(truncate(field)));
    }
    let file: SettingsFile =
        serde_json::from_value(value).map_err(|e| Failure::Damaged(e.to_string()))?;
    if let Some((id, _)) = file.sections.iter().find(|(_, v)| !v.is_object()) {
        return Err(Failure::Damaged(format!(
            "section \"{}\" is not an object",
            truncate(id)
        )));
    }
    Ok(Some(file))
}

fn truncate(id: &str) -> String {
    id.chars().take(crate::schema::MAX_ID_LEN).collect()
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Moves a file aside to the first free slot of `kind` (`.corrupt`, `.old-form`, `.v7`); the last one is replaced when all are taken.
fn keep_aside(path: &Path, kind: &str) -> Result<String, String> {
    let base = file_name(path);
    let slot = |n: u32| {
        path.with_file_name(if n == 0 {
            format!("{base}.{kind}")
        } else {
            format!("{base}.{kind}.{n}")
        })
    };
    let target = (0..MAX_KEPT)
        .map(slot)
        // A slot that can't be looked at may hold a copy: it counts as taken.
        .find(|p| matches!(there(p.symlink_metadata()), There::No))
        .unwrap_or_else(|| slot(MAX_KEPT - 1));
    moved(path, &target)
}

/// Writes `file` (as [`FORMAT_VERSION`]) to `path` atomically: a temporary file next to it, flushed, then renamed over
/// the old one. Creates the folder. On failure the old file is untouched and the temporary file is removed.
pub fn save(path: &Path, file: &SettingsFile) -> std::io::Result<()> {
    let doc = SettingsFile {
        version: FORMAT_VERSION,
        sections: file.sections.clone(),
    };
    let mut bytes = serde_json::to_vec_pretty(&doc).map_err(std::io::Error::other)?;
    bytes.push(b'\n');
    write_atomic(path, &bytes)
}

/// Writes `bytes` to `path` atomically (see [`save`]): the shared `paddock_env::write_atomic`.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    Ok(paddock_env::write_atomic(path, bytes, false)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn a_missing_file_is_defaults_without_a_problem() {
        let t = temp();
        assert_eq!(load(&t.path().join(FILE_NAME)), Loaded::default());
    }

    #[test]
    fn a_saved_file_reads_back_and_leaves_no_temporary_files() {
        let t = temp();
        let path = t.path().join("deep/settings.json");
        let mut file = SettingsFile::default();
        file.sections
            .insert("pd.appearance".into(), json!({ "theme": "dark" }));
        save(&path, &file).unwrap();
        let back = load(&path);
        assert_eq!(back.problem, None);
        assert_eq!(back.file.version, FORMAT_VERSION);
        assert_eq!(back.file.sections, file.sections);
        let names: Vec<String> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["settings.json"]);
        // An older file without a version reads.
        std::fs::write(&path, r#"{ "sections": { "a": { "x": 1 } } }"#).unwrap();
        assert_eq!(load(&path).file.sections["a"], json!({ "x": 1 }));
    }

    #[test]
    fn a_damaged_file_gives_defaults_one_problem_and_is_kept_aside() {
        let t = temp();
        let path = t.path().join(FILE_NAME);
        for (n, text) in [
            "{ nope",
            "[1, 2]",
            r#"{"version":1,"sections":{"a":3}}"#,
            r#"{"version":"x"}"#,
            // Cut off in the middle, so nobody can tell which form it had.
            r#"{"version":1,"launchAtLogin":true,"sampling":{"inter"#,
        ]
        .iter()
        .enumerate()
        {
            std::fs::write(&path, text).unwrap();
            let loaded = load(&path);
            let p = loaded.problem.expect("a problem");
            assert_eq!(p.kind, LoadProblemKind::Damaged, "{text}");
            assert_eq!(loaded.file, SettingsFile::default());
            let kept = if n == 0 {
                "settings.json.corrupt".to_string()
            } else {
                format!("settings.json.corrupt.{n}")
            };
            assert_eq!(p.kept_as.as_deref(), Some(kept.as_str()));
            assert!(
                p.message.contains("Defaults are in use") && p.message.contains(&kept),
                "{}",
                p.message
            );
            assert!(!path.try_exists().unwrap() && t.path().join(&kept).try_exists().unwrap());
        }
        // Every slot is taken: the last one is reused.
        std::fs::write(&path, "x").unwrap();
        assert_eq!(
            load(&path).problem.unwrap().kept_as.as_deref(),
            Some("settings.json.corrupt.4")
        );
        std::fs::write(&path, "y").unwrap();
        assert_eq!(
            load(&path).problem.unwrap().kept_as.as_deref(),
            Some("settings.json.corrupt.4")
        );
    }

    #[test]
    fn an_oversized_file_is_damaged() {
        let t = temp();
        let path = t.path().join(FILE_NAME);
        std::fs::write(&path, vec![b' '; (MAX_FILE_BYTES + 1) as usize]).unwrap();
        let p = load(&path).problem.unwrap();
        assert_eq!(p.kind, LoadProblemKind::Damaged);
        assert!(p.message.contains("larger than 1024 KB"));
    }

    #[test]
    fn a_newer_file_is_not_read_and_kept_for_the_newer_app() {
        let t = temp();
        let path = t.path().join(FILE_NAME);
        std::fs::write(
            &path,
            r#"{ "version": 7, "sections": { "a": { "x": 1 } } }"#,
        )
        .unwrap();
        let loaded = load(&path);
        assert_eq!(loaded.file, SettingsFile::default());
        let p = loaded.problem.unwrap();
        assert_eq!(
            (p.kind, p.kept_as.as_deref()),
            (LoadProblemKind::Newer, Some("settings.json.v7"))
        );
        assert!(p.message.contains("format 7"));
        // A second one, after another downgrade, does not take the place of the first.
        std::fs::write(&path, r#"{ "version": 7, "sections": {} }"#).unwrap();
        let kept = load(&path).problem.unwrap().kept_as;
        assert_eq!(kept.as_deref(), Some("settings.json.v7.1"));
        let first = std::fs::read_to_string(t.path().join("settings.json.v7")).unwrap();
        assert!(first.contains(r#""x": 1"#), "{first}");
    }

    /// A newer version may have added fields beside the ones we know.
    #[test]
    fn a_newer_file_with_more_fields_is_newer_and_not_of_an_older_version() {
        let t = temp();
        let path = t.path().join(FILE_NAME);
        std::fs::write(&path, r#"{"version":2,"sections":{},"profiles":[]}"#).unwrap();
        assert!(peek(&path).unwrap_err().contains("newer app (format 2)"));
        let p = load(&path).problem.unwrap();
        assert_eq!(
            (p.kind, p.kept_as.as_deref()),
            (LoadProblemKind::Newer, Some("settings.json.v2"))
        );
    }

    #[test]
    fn a_file_of_another_form_is_not_called_damaged_and_is_kept_as_it_is() {
        for text in [
            r#"{"launchAtLogin":true,"sampling":{"intervalMs":1000}}"#,
            r#"{"version":1,"other":true}"#,
            r#"{"version":1,"sections":{},"other":true}"#,
            r#"{"version":"1.0","theme":"dark"}"#,
        ] {
            let t = temp();
            let path = t.path().join(FILE_NAME);
            std::fs::write(&path, text).unwrap();
            assert!(peek(&path).unwrap_err().contains("another form"), "{text}");
            assert!(path.try_exists().unwrap(), "a look moves nothing");
            let loaded = load(&path);
            assert_eq!(
                (&loaded.file, &loaded.keep),
                (&SettingsFile::default(), &None)
            );
            let p = loaded.problem.expect("the person is told");
            assert_eq!(p.kind, LoadProblemKind::OtherForm, "{text}");
            assert_eq!(
                p.message,
                "These settings have a form that this version doesn't use, probably from an older version. Defaults are in use; the file \
                 was kept as settings.json.old-form."
            );
            let kept = t.path().join(p.kept_as.unwrap());
            assert_eq!(std::fs::read_to_string(kept).unwrap(), text);
            assert!(
                !path.try_exists().unwrap(),
                "the next save writes a new one"
            );
        }
    }

    #[test]
    fn a_folder_in_place_of_the_file_is_unreadable_and_left_alone() {
        let t = temp();
        let path = t.path().join(FILE_NAME);
        std::fs::create_dir(&path).unwrap();
        let p = load(&path).problem.unwrap();
        assert_eq!((p.kind, p.kept_as), (LoadProblemKind::Unreadable, None));
        assert!(paddock_testkit::path::is_dir(&path));
        assert!(
            save(&path, &SettingsFile::default()).is_err(),
            "a folder is not replaced"
        );
        let leftovers = std::fs::read_dir(t.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(
            leftovers, 0,
            "the temporary file is removed after a failed write"
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_file_is_left_alone() {
        use std::os::unix::fs::PermissionsExt;
        let t = temp();
        let path = t.path().join(FILE_NAME);
        std::fs::write(&path, "{}").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable = std::fs::File::open(&path).is_ok(); // root reads anything
        let loaded = load(&path);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let kind = loaded.problem.map(|p| p.kind);
        assert!(
            readable || kind == Some(LoadProblemKind::Unreadable),
            "{kind:?}"
        );
        assert!(
            path.try_exists().unwrap(),
            "an unreadable file is left where it is"
        );
        // A folder that cannot be searched: the metadata itself fails.
        let locked = t.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        let shut = paddock_testkit::shut_folder(&locked, 0o000);
        let inner = load(&locked.join(FILE_NAME));
        drop(shut);
        let kind = inner.problem.map(|p| p.kind);
        assert!(
            readable || kind == Some(LoadProblemKind::Unreadable),
            "{kind:?}"
        );
    }
}

//! What an install leaves in its folder, written last: where the program that installed the front keeps its state and its run logs, and what
//! was installed from where. The front knows no project, so without the folders its records would go to the per-user folder and no view of
//! the installing program would show them.

use crate::program::Around;
use paddock_env::{There, there};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The file beside the names, in the installed folder.
pub const FILE: &str = paddock_env::fronts::FILE;

/// The last install that came to its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Left {
    /// The installing program's state folder.
    pub state: PathBuf,
    /// Its run logs.
    pub runs: PathBuf,
    /// How a person calls the installing program.
    pub called: String,
    /// The checkout in which it is called so; `None`: it is a program of its own.
    pub tree: Option<PathBuf>,
    /// The name of the copy that the names run.
    pub program: String,
    /// The commit the program was built from, where that is known.
    pub commit: Option<String>,
}

/// Writes `left` into `dir`, whole or not at all.
///
/// # Errors
///
/// When the file cannot be written.
pub fn write(dir: &Path, left: &Left) -> std::io::Result<()> {
    let text = json!({
        "state": left.state.to_string_lossy(), "runs": left.runs.to_string_lossy(), "called": left.called,
        "tree": left.tree.as_ref().map(|t| t.to_string_lossy()), "program": left.program, "commit": left.commit,
    });
    paddock_env::write_atomic(&dir.join(FILE), text.to_string().as_bytes(), false)
        .map_err(std::io::Error::other)
}

/// The file in `dir`; `None`: there is none.
fn said(dir: &Path) -> Result<Option<Value>, String> {
    let file = dir.join(FILE);
    match there(std::fs::read(&file)) {
        There::Yes(text) => serde_json::from_slice(&text)
            .map(Some)
            .map_err(|e| format!("{} is damaged: {e}", file.display())),
        There::No => Ok(None),
        There::NotKnown(e) => Err(format!("{}: {e}", file.display())),
    }
}

fn folder(said: Option<&Value>, key: &str) -> Option<PathBuf> {
    Some(PathBuf::from(said?.get(key)?.as_str()?)).filter(|p| p.is_absolute())
}

/// What the front in `dir` is told, and what is wrong with that: a file that is missing or cannot be read tells nothing, and the machine's
/// own folders are used.
pub fn read(dir: &Path) -> (Around, Option<String>) {
    let (said, wrong) = match said(dir) {
        Ok(said) => (said, None),
        Err(why) => (
            None,
            Some(format!("{why}. The records go to the default folder")),
        ),
    };
    let around = Around {
        state: folder(said.as_ref(), "state"),
        runs: folder(said.as_ref(), "runs"),
        ..Around::default()
    };
    (around, wrong)
}

/// The last install into `dir` that came to its end; `None`: there was none.
///
/// # Errors
///
/// When its file cannot be read, is damaged or does not hold all of it.
pub fn left(dir: &Path) -> Result<Option<Left>, String> {
    let Some(said) = said(dir)? else {
        return Ok(None);
    };
    let text = |key: &str| Some(said.get(key)?.as_str()?.to_string());
    let left = || {
        Some(Left {
            state: folder(Some(&said), "state")?,
            runs: folder(Some(&said), "runs")?,
            called: text("called")?,
            tree: folder(Some(&said), "tree"),
            program: text("program")?,
            commit: text("commit"),
        })
    };
    let whole = left().ok_or_else(|| {
        format!(
            "{} does not hold all of an install",
            dir.join(FILE).display()
        )
    });
    whole.map(Some)
}

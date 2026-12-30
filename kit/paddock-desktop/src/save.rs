//! Saving a file where the person wants it: the system's own window asks for the place. It opens in the folder of the last time.

use crate::dialogs::{Choice, Question, ask};
use crate::layout;
use gpui::text::t;
use gpui::{AnyWindowHandle, App, AsyncApp, Result, Task};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Its part of the layout file.
const KEPT: &str = "save";

/// Asks where to save. `None`: nowhere. `name` is suggested; what no system takes in a name becomes `-`.
pub fn ask_where(name: &str, cx: &mut App) -> Task<Result<Option<PathBuf>>> {
    let kept = layout::get(KEPT, cx).and_then(|kept| kept["folder"].as_str().map(PathBuf::from));
    let name = file_name(name);
    cx.spawn(async move |cx| {
        // A folder on a server that is away answers late.
        let folder = cx.background_executor().spawn(async move { start_in(kept) }).await;
        let asked = cx.update(|cx| cx.prompt_for_new_path(&folder, Some(&name)));
        // Nobody answers when the program ends.
        let Ok(answer) = asked.await else { return Ok(None) };
        let place = answer?;
        // One that JSON can't hold is asked for again the next time.
        if let Some(folder) = place.as_deref().and_then(Path::parent).and_then(Path::to_str) {
            cx.update(|cx| layout::store(KEPT, json!({ "folder": folder }), cx));
        }
        Ok(place)
    })
}

/// Asks where to save, and writes there what `make` gives; a file that is there is replaced whole or not at all. When it fails, a dialog over
/// `parent` says why and offers another place. The answer is where the file is, or `None` when there is none.
pub fn save(
    parent: AnyWindowHandle,
    name: &str,
    make: impl FnOnce() -> Result<Vec<u8>> + Send + 'static,
    cx: &mut App,
) -> Task<Option<PathBuf>> {
    let name = name.to_owned();
    // When whoever asked stops waiting, the file is still written, or the person hears why not.
    let (tell, told) = futures::channel::oneshot::channel();
    cx.spawn(async move |cx| {
        let saved = run(parent, &name, make, cx).await;
        // Whoever asked may have stopped waiting.
        let _ = tell.send(saved);
    })
    .detach();
    cx.spawn(async move |_| told.await.unwrap_or(None))
}

async fn run(
    parent: AnyWindowHandle,
    name: &str,
    make: impl FnOnce() -> Result<Vec<u8>> + Send + 'static,
    cx: &mut AsyncApp,
) -> Option<PathBuf> {
    let mut made = None;
    let mut make = Some(make);
    loop {
        let failed = match cx.update(|cx| ask_where(name, cx)).await {
            Ok(None) => return None,
            Ok(Some(place)) => {
                let (to, make) = (place.clone(), make.take());
                let content: Option<Arc<Vec<u8>>> = made.clone();
                let written = cx.background_executor().spawn(async move {
                    let content = match (content, make) {
                        (Some(content), _) => content,
                        (None, Some(make)) => Arc::new(make()?),
                        // It failed before, and that has been told.
                        (None, None) => anyhow::bail!("there is nothing to write"),
                    };
                    let done = paddock_env::write_atomic(&to, &content, false);
                    Ok((content, done))
                });
                match written.await {
                    Ok((_, Ok(()))) => return Some(place),
                    Ok((content, Err(e))) => {
                        made = Some(content);
                        (e.into(), true)
                    }
                    // Another place doesn't help.
                    Err(e) => (e, false),
                }
            }
            Err(e) => (e, false),
        };
        let (why, elsewhere) = failed;
        // The whole reason names the place, and that is the person's. What the system answered is enough here.
        let answered = why
            .chain()
            .find_map(|e| e.downcast_ref::<std::io::Error>())
            .map(std::io::Error::kind);
        log::error!("a file was not saved; the system's answer: {answered:?}");
        let question = Question {
            title: t("save-failed"),
            message: format!("{why:#}").into(),
            choices: if elsewhere {
                vec![Choice::new("elsewhere", t("save-elsewhere"))]
            } else {
                vec![]
            },
        };
        match cx.update(|cx| ask(parent, question, cx)).await {
            Ok(Some(_)) => {}
            Ok(None) => return None,
            Err(e) => {
                log::error!("nobody could be told that a file was not saved: {e}");
                return None;
            }
        }
    }
}

/// The folder of the last time while it is there, else the person's own.
fn start_in(kept: Option<PathBuf>) -> PathBuf {
    kept.filter(|folder| folder.is_dir())
        .or_else(std::env::home_dir)
        .unwrap_or_default()
}

/// A name that each system takes.
fn file_name(name: &str) -> String {
    let odd = |c: char| c.is_control() || r#"/\:*?"<>|"#.contains(c);
    // Windows drops a dot or a space at the end, and Unix hides a file with a dot at the start.
    let name = name.replace(odd, "-");
    let name = name.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if name.is_empty() { "file".into() } else { name.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_suggested_name_is_one_on_every_system() {
        assert_eq!(file_name("Week 52, 10:30.md"), "Week 52, 10-30.md");
        assert_eq!(file_name("../a\\b\n."), "-a-b-");
        assert_eq!(file_name(" .. "), "file");
        assert_eq!(file_name("Übersicht é.csv"), "Übersicht é.csv");
    }
}

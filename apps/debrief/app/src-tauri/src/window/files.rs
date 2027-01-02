//! Files that come to a window: dropped on it, or sent by another program.

use super::{desk, menus};
use crate::window_manager::{self, OpenChoice};
use crate::windows::{CurrentWindow, Windows};
use crate::{instance, CmdResult};
use gpui::{App, AppContext, AsyncApp};
use paddock_desktop::dialogs::{self, Choice, Question};
use paddock_desktop::notices::NoticeSeverity;
use std::path::PathBuf;

/// So many names stand in the question.
const NAMES: usize = 5;

/// Files were dropped on the window with this label. They open there.
pub(super) fn dropped(label: String, paths: Vec<PathBuf>, cx: &mut App) {
    // A folder on a server that doesn't answer must not hold the window up.
    let found = cx.background_spawn(async move { (instance::existing(&paths), paths.len()) });
    cx.spawn(async move |cx| {
        let (there, all) = found.await;
        cx.update(|cx| {
            if there.len() < all {
                let text = match all - there.len() {
                    1 => "One of the dropped files can't be read, so it was not opened.".to_string(),
                    n => format!("{n} of the dropped files can't be read, so they were not opened."),
                };
                menus::tell(NoticeSeverity::Warning, text, cx);
            }
            window_manager::dropped(desk::app(cx), &label, there);
        });
    })
    .detach();
}

/// Files wait in the window with this label, and the page that opens them isn't there yet.
pub(super) fn wait(label: &str, cx: &mut App) {
    let text = match desk::app(cx).state::<Windows>().get(label).map_or(0, |work| work.pending()) {
        0 => return,
        1 => "A file waits here: Debrief can't open it yet.".to_string(),
        n => format!("{n} files wait here: Debrief can't open them yet."),
    };
    menus::tell(NoticeSeverity::Info, text, cx);
}

/// Asks in the window with this label where the files open that another program sent.
pub(super) fn asks(label: String, names: Vec<String>, cx: &mut App) {
    cx.spawn(async move |cx| {
        let answer = ask(&label, &names, cx).await;
        cx.update(|cx| {
            let app = desk::app(cx).clone();
            let Some(work) = app.state::<Windows>().get(&label) else {
                return log::warn!("The window that asked where to open files has gone, and the files with it");
            };
            let choice = match &answer {
                Ok(choice) => *choice,
                Err(_) => OpenChoice::Cancel,
            };
            let done = CurrentWindow::of(&app, work.label()).map(|window| window_manager::resolve_open(app.clone(), window, choice));
            cx.spawn(async move |cx| {
                let opened: CmdResult<()> = match done {
                    Ok(done) => done.await,
                    Err(e) => Err(e),
                };
                let why = answer.err().or_else(|| opened.err().map(|e| e.to_string()));
                cx.update(|cx| menus::failed("Open files", why.map(|why| format!("The files were not opened: {why}")), cx));
            })
            .detach();
        });
    })
    .detach();
}

/// The answer, or why nobody could be asked.
async fn ask(label: &str, names: &[String], cx: &mut AsyncApp) -> Result<OpenChoice, String> {
    let showing = cx.update(|cx| desk::show(label, cx)).ok_or("the window has gone")?;
    let window = showing.await.map_err(|e| e.to_string())?;
    let asked = cx.update(|cx| {
        let mut window = window;
        // Another question may be open: this one stands over it.
        while let Some(dialog) = dialogs::blocking(window.window_id(), cx) {
            window = dialog;
        }
        dialogs::ask(window, question(names), cx)
    });
    Ok(match asked.await.map_err(|e| e.to_string())? {
        Some("new") => OpenChoice::NewWindow,
        Some(_) => OpenChoice::Here,
        None => OpenChoice::Cancel,
    })
}

fn question(names: &[String]) -> Question {
    let (title, where_to) = match names.len() {
        1 => ("Open 1 file".to_string(), "Where should Debrief open this file?"),
        n => (format!("Open {n} files"), "Where should Debrief open these files?"),
    };
    let mut listed = names.iter().take(NAMES).cloned().collect::<Vec<_>>().join(", ");
    if names.len() > NAMES {
        listed += &format!(" and {} more", names.len() - NAMES);
    }
    Question {
        title: title.into(),
        message: format!("{where_to} {listed}").into(),
        choices: vec![Choice::new("new", "Open in new window"), Choice::new("here", "Open in this window")],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_question_names_five_files_and_counts_the_rest() {
        let names = |n: usize| (1..=n).map(|n| format!("{n}.log")).collect::<Vec<_>>();
        let one = question(&names(1));
        assert_eq!(
            [one.title, one.message],
            ["Open 1 file", "Where should Debrief open this file? 1.log"]
        );
        let many = question(&names(7));
        assert_eq!(
            [many.title, many.message],
            [
                "Open 7 files",
                "Where should Debrief open these files? 1.log, 2.log, 3.log, 4.log, 5.log and 2 more"
            ]
        );
    }
}

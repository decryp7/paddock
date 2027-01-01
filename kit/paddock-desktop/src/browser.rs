//! Opens web addresses in the person's browser, and folders in the file manager. GPUI's own call says nothing when that fails, so Clippy forbids it.

use crate::dialogs::{Choice, Question, ask_on_top};
use gpui::text::t;
use gpui::{AnyWindowHandle, App, AppContext, AsyncApp, ClipboardItem, Global, Task};
use std::path::Path;
use std::sync::Arc;

/// Opens something, or says why not.
type Opens = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

/// What opens things outside the program.
#[derive(Clone)]
struct Browser {
    address: Opens,
    /// A page of the Windows settings.
    settings: Opens,
    folder: Opens,
}

impl Global for Browser {}

/// From now on addresses go to the real browser. Only [`system::real`](crate::system::real) names it, so no test opens one.
pub(crate) fn connect(cx: &mut App) {
    cx.set_global(Browser {
        address: Arc::new(|address| paddock_files::browser::open(address).map_err(|e| e.message)),
        settings: Arc::new(|page| paddock_files::browser::open_settings(page).map_err(|e| e.message)),
        folder: Arc::new(|folder| paddock_files::browser::open_folder(Path::new(folder)).map_err(|e| e.message)),
    });
}

/// Has it opened away from the window's thread.
fn opens(what: String, how: fn(&Browser) -> &Opens, cx: &App) -> Task<Result<(), String>> {
    let open = cx.try_global::<Browser>().map(|b| how(b).clone());
    cx.background_spawn(async move {
        match open {
            Some(open) => open(&what),
            None => Err("this program is not connected to a browser".into()),
        }
    })
}

/// Opens `address` in the browser, away from the window's thread. When that doesn't work, a dialog gives the person the reason and the
/// address to copy. The task ends when the browser has it or the dialog is answered.
pub fn open(address: &str, cx: &mut App) -> Task<()> {
    let address = address.to_owned();
    // The one that was clicked in. Another may be in front by the time there is an answer.
    let window = cx.active_window();
    let opened = opens(address.clone(), |b| &b.address, cx);
    cx.spawn(async move |cx| {
        let Err(why) = opened.await else { return };
        // The address may hold what the person looks for, so the log goes without it.
        log::warn!("a web address was not opened: {why}");
        let question = Question {
            title: t("browser-not"),
            message: t("browser-says").replace("{why}", &why).replace("{address}", &address).into(),
            choices: vec![Choice::new("copy-address", t("browser-copy"))],
        };
        give(question, address, window, cx).await;
    })
}

/// Opens a folder in the file manager, away from the window's thread. When that doesn't work, a dialog gives the person the reason and the
/// place to copy.
pub fn open_folder(folder: &Path, cx: &mut App) -> Task<()> {
    let window = cx.active_window();
    let shown = folder.display().to_string();
    let opened = match folder.to_str() {
        Some(folder) => opens(folder.to_owned(), |b| &b.folder, cx),
        None => Task::ready(Err("its name has characters that are no text".into())),
    };
    cx.spawn(async move |cx| {
        let Err(why) = opened.await else { return };
        log::warn!("a folder was not opened: {why}");
        let question = Question {
            title: t("folder-not"),
            message: t("folder-says").replace("{why}", &why).replace("{folder}", &shown).into(),
            choices: vec![Choice::new("copy-folder", t("folder-copy"))],
        };
        give(question, shown, window, cx).await;
    })
}

/// Tells the person, and gives them `what` to copy.
async fn give(question: Question, what: String, window: Option<AnyWindowHandle>, cx: &mut AsyncApp) {
    let Some(asked) = cx.update(|cx| ask_on_top(window, question, cx)) else {
        return log::error!("there is no window to say so");
    };
    match asked.await {
        Ok(Some(_)) => cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(what))),
        Ok(None) => (),
        Err(e) => log::error!("the person was not told: {e}"),
    }
}

/// Opens a page of the Windows settings, such as `ms-settings:taskbar`. It says why not, also on another system.
pub fn open_settings(page: &str, cx: &App) -> Task<Result<(), String>> {
    opens(page.to_owned(), |b| &b.settings, cx)
}

/// For a test: from now on whatever would be opened goes to what comes back. `fails`: why none of it opens.
#[cfg(any(test, feature = "test-support"))]
pub fn pretend(fails: Option<&'static str>, cx: &mut App) -> Arc<std::sync::Mutex<Vec<String>>> {
    let got = Arc::new(std::sync::Mutex::new(Vec::new()));
    let gets = got.clone();
    let takes: Opens = Arc::new(move |what| {
        gets.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(what.to_owned());
        fails.map_or(Ok(()), |why| Err(why.into()))
    });
    cx.set_global(Browser {
        settings: takes.clone(),
        folder: takes.clone(),
        address: Arc::new(move |address| {
            paddock_files::browser::check(address).map_err(|e| e.message)?;
            takes(address)
        }),
    });
    got
}

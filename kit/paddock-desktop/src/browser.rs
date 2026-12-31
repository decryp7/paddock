//! Opens web addresses in the person's browser. GPUI's own call says nothing when that fails, so Clippy forbids it.

use crate::dialogs::{Choice, Question, ask_on_top};
use gpui::text::t;
use gpui::{App, AppContext, ClipboardItem, Global, Task};
use std::sync::Arc;

/// Opens something, or says why not.
type Opens = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

/// What opens things outside the program.
#[derive(Clone)]
struct Browser {
    address: Opens,
    /// A page of the Windows settings.
    settings: Opens,
}

impl Global for Browser {}

/// From now on addresses go to the real browser. Only [`system::real`](crate::system::real) names it, so no test opens one.
pub(crate) fn connect(cx: &mut App) {
    cx.set_global(Browser {
        address: Arc::new(|address| paddock_files::browser::open(address).map_err(|e| e.message)),
        settings: Arc::new(|page| paddock_files::browser::open_settings(page).map_err(|e| e.message)),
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
        let Some(asked) = cx.update(|cx| ask_on_top(window, question, cx)) else {
            return log::error!("there is no window to say so");
        };
        match asked.await {
            Ok(Some(_)) => cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(address))),
            Ok(None) => (),
            Err(e) => log::error!("the person was not told: {e}"),
        }
    })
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
        address: Arc::new(move |address| {
            paddock_files::browser::check(address).map_err(|e| e.message)?;
            takes(address)
        }),
    });
    got
}

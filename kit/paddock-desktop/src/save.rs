//! Saving a file where the person wants it: the system's own window asks for the place. It opens in the folder of the last time.
//! [`ask_folder`] and [`ask_file`] ask for what is there already.

use crate::dialogs::{Choice, NotAsked, Question, ask_on_top};
use crate::layout;
use futures::FutureExt;
use futures::channel::oneshot;
use futures::future::{Either, Shared, select};
use gpui::text::t;
use gpui::{AnyWindowHandle, App, AsyncApp, Global, PathPromptOptions, Result, SharedString, Task};
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// Its part of the layout file.
const KEPT: &str = "save";
/// So long the program waits at its end for a file, before it asks the person. That long it also waits for a window to ask over.
const PATIENCE: Duration = Duration::from_secs(2);

/// The files that are on their way: from the choice of a place until the file is there, or the person knows that it isn't.
#[derive(Default)]
struct Running(Vec<OnItsWay>);

impl Global for Running {}

#[derive(Clone)]
struct OnItsWay {
    /// Ends when its sender is dropped.
    done: Shared<oneshot::Receiver<()>>,
    /// It failed, and the person is told.
    failed: Rc<Cell<bool>>,
    /// Ends when the file that is being written now is there, or can't be.
    written: Writing,
}

type Writing = Rc<RefCell<Option<Shared<oneshot::Receiver<()>>>>>;

/// Whether a file is on its way.
pub(crate) fn is_running(cx: &mut App) -> bool {
    next(cx).is_some()
}

/// The first file that is on its way still. Only those that are done leave the list.
fn next(cx: &mut App) -> Option<OnItsWay> {
    let running = &mut cx.default_global::<Running>().0;
    running.retain(|file| file.done.clone().now_or_never().is_none());
    running.first().cloned()
}

/// Ends when nothing is being written any more. It needs nobody's answer: a file whose place the person still chooses isn't waited for.
pub(crate) fn written(cx: &mut App) -> impl Future<Output = ()> + use<> {
    let all = &cx.default_global::<Running>().0;
    let all: Vec<_> = all.iter().filter_map(|file| file.written.borrow().clone()).collect();
    async move {
        for file in all {
            // Its sender goes with the work.
            gpui::if_there(file.await);
        }
    }
}

/// A file on its way, until this is dropped.
pub(crate) struct OnTheWay {
    _there: oneshot::Sender<()>,
    failed: Rc<Cell<bool>>,
    written: Writing,
}

impl OnTheWay {
    /// Counts one more file. The person has chosen its place.
    pub(crate) fn begin(cx: &mut App) -> Self {
        let (there, done) = oneshot::channel();
        let way = Self {
            _there: there,
            failed: Rc::default(),
            written: Writing::default(),
        };
        cx.default_global::<Running>().0.push(OnItsWay {
            done: done.shared(),
            failed: way.failed.clone(),
            written: way.written.clone(),
        });
        way
    }

    /// The writing begins. It ends when what comes back here is dropped.
    pub(crate) fn writes(&self) -> oneshot::Sender<()> {
        let (there, writing) = oneshot::channel();
        *self.written.borrow_mut() = Some(writing.shared());
        there
    }

    /// It failed, and the person hears that in a dialog. False: it is tried again.
    pub(crate) fn failed(&self, failed: bool) {
        self.failed.set(failed);
    }
}

/// A file that is being written until what comes back here is dropped.
#[cfg(any(test, feature = "test-support"))]
pub fn pretend(cx: &mut App) -> impl Sized + use<> {
    let way = OnTheWay::begin(cx);
    (way.writes(), way)
}

/// Nobody waits for them any more.
fn forget(cx: &mut App) {
    cx.default_global::<Running>().0.clear();
}

/// Waits for the files that are being saved before the program ends, also for one that begins meanwhile. For one that takes long the person
/// decides; false: the program stays.
pub(crate) async fn may_end(cx: &mut AsyncApp) -> bool {
    while let Some(file) = cx.update(next) {
        // clock: matter — the quiet wait ends and the person is asked whether to quit; the file is still being saved
        while let Either::Right(_) = select(file.done.clone(), cx.background_executor().timer(PATIENCE)).await {
            let nobody = cx.update(|cx| cx.windows().is_empty());
            if nobody {
                log::error!("the program ends while a file is being saved, and there is no window to ask over");
                cx.update(forget);
                return true;
            }
            // Its own question is open already.
            if file.failed.get() {
                continue;
            }
            let question = Question {
                title: t("save-running-title"),
                message: t("save-running"),
                choices: vec![Choice::new("quit", t("keeping-quit")).destroys()],
            };
            let Some(asked) = cx.update(|cx| ask_on_top(None, question, cx)) else {
                continue;
            };
            match asked.await {
                Ok(Some(_)) => {
                    log::warn!("the program ends while a file is being saved; the person wanted it");
                    cx.update(forget);
                    return true;
                }
                Ok(None) if file.done.clone().now_or_never().is_none() => return false,
                // conformance: dropped-error — it is there by now; or another dialog came first, and it is asked again
                Ok(None) | Err(_) => {}
            }
        }
    }
    true
}

/// Asks where to save. `None`: nowhere. `name` is suggested; what no system takes in a name becomes `-`.
pub fn ask_where(name: &str, cx: &mut App) -> Task<Result<Option<PathBuf>>> {
    ask_from(KEPT, name, cx)
}

/// The same, beginning in the folder that was the last one for this kind of file.
pub(crate) fn ask_from(kept_as: &'static str, name: &str, cx: &mut App) -> Task<Result<Option<PathBuf>>> {
    let kept = layout::get(kept_as, cx).and_then(|kept| kept["folder"].as_str().map(PathBuf::from));
    let name = file_name(name);
    cx.spawn(async move |cx| {
        // A folder on a server that is away answers late.
        let folder = cx.background_executor().spawn(async move { start_in(kept) }).await;
        let asked = cx.update(|cx| cx.prompt_for_new_path(&folder, Some(&name)));
        // conformance: dropped-error — nobody answers when the program ends
        let Ok(answer) = asked.await else { return Ok(None) };
        let place = answer?;
        // One that JSON can't hold is asked for again the next time.
        if let Some(folder) = place.as_deref().and_then(Path::parent).and_then(Path::to_str) {
            cx.update(|cx| layout::store(kept_as, json!({ "folder": folder }), cx));
        }
        Ok(place)
    })
}

/// Asks for a folder. `None`: the person chose none. Whoever needs its name as text says so when it has none ([`Path::to_str`]).
pub fn ask_folder(cx: &mut App) -> Task<Result<Option<PathBuf>>> {
    ask_for_one(false, None, cx)
}

/// Asks for a file to open. `None`: the person chose none. `button` is the word on the button that takes it, such as "Import".
/// `endings` are those that fit, without the dot; without any, every file does. The system's window shows the others too, and one of them is
/// an error that says so in words for the person.
pub fn ask_file(button: impl Into<SharedString>, endings: &'static [&'static str], cx: &mut App) -> Task<Result<Option<PathBuf>>> {
    let asked = ask_for_one(true, Some(button.into()), cx);
    cx.foreground_executor().spawn(async move {
        let file = asked.await?;
        let fits = |file: &Path| {
            let ending = file.extension().unwrap_or_default();
            endings.is_empty() || endings.iter().any(|fits| ending.eq_ignore_ascii_case(fits))
        };
        if file.as_deref().is_none_or(fits) {
            return Ok(file);
        }
        let endings: Vec<_> = endings.iter().map(|ending| format!(".{ending}")).collect();
        anyhow::bail!(t("open-other-ending").replace("{endings}", &endings.join(" or ")))
    })
}

fn ask_for_one(files: bool, button: Option<SharedString>, cx: &mut App) -> Task<Result<Option<PathBuf>>> {
    let asked = cx.prompt_for_paths(PathPromptOptions {
        files,
        directories: !files,
        multiple: false,
        prompt: button,
    });
    cx.spawn(async move |_| {
        // conformance: dropped-error — nobody answers when the program ends
        let Ok(answer) = asked.await else { return Ok(None) };
        Ok(answer?.and_then(|places| places.into_iter().next()))
    })
}

/// Asks where to save, and writes there what `make` gives; a file that is there is replaced whole or not at all. When it fails, a dialog over
/// `parent`, or over what is open by then, says why and offers another place. The answer is where the file is, or `None` when there is none.
pub fn save(
    parent: AnyWindowHandle,
    name: &str,
    make: impl FnOnce() -> Result<Vec<u8>> + Send + 'static,
    cx: &mut App,
) -> Task<Option<PathBuf>> {
    let name = name.to_owned();
    // When whoever asked stops waiting, the file is still written, or the person hears why not.
    let (tell, told) = oneshot::channel();
    cx.spawn(async move |cx| {
        let saved = run(parent, &name, make, cx).await;
        // Whoever asked may have stopped waiting.
        if tell.send(saved).is_err() {
            log::debug!("nobody waits for the answer any more");
        }
    })
    .detach();
    // conformance: dropped-error — nobody tells only when the program ends, and then there is no file to name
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
    // While this is there, the program doesn't end.
    let mut on_its_way: Option<OnTheWay> = None;
    loop {
        if let Some(way) = &on_its_way {
            way.failed(false);
        }
        let (why, elsewhere) = match cx.update(|cx| ask_where(name, cx)).await {
            Ok(None) => return None,
            Ok(Some(place)) => {
                let there = on_its_way.get_or_insert_with(|| cx.update(OnTheWay::begin)).writes();
                let (to, make) = (place.clone(), make.take());
                let content: Option<Arc<Vec<u8>>> = made.clone();
                let writes = cx.background_executor().spawn(async move {
                    let _there = there;
                    let content = match (content, make) {
                        (Some(content), _) => content,
                        (None, Some(make)) => Arc::new(make()?),
                        // It failed before, and that has been told.
                        (None, None) => anyhow::bail!("there is nothing to write"),
                    };
                    let done = paddock_env::write_atomic(&to, &content, false);
                    Ok((content, done))
                });
                match writes.await {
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
        if let Some(way) = &on_its_way {
            way.failed(true);
        }
        // The whole reason names the place, and that is the person's. What the system answered is enough here.
        let answered = why
            .chain()
            .find_map(|e| e.downcast_ref::<std::io::Error>())
            .map(std::io::Error::kind);
        log::error!("a file was not saved; the system's answer: {answered:?}");
        match say(parent, format!("{why:#}"), elsewhere, cx).await {
            Ok(Some(_)) => {}
            Ok(None) => return None,
            Err(e) => {
                log::error!("nobody could be told that a file was not saved: {e}");
                return None;
            }
        }
    }
}

/// Tells the person that a file was not saved, over `parent` or over what is open by now.
pub(crate) async fn say_failed(parent: AnyWindowHandle, why: String, cx: &mut AsyncApp) {
    if let Err(e) = say(parent, why, false, cx).await {
        log::error!("nobody could be told that a file was not saved: {e}");
    }
}

/// Tells the person. While there is no window, or a dialog opens just now, it waits.
async fn say(parent: AnyWindowHandle, why: String, elsewhere: bool, cx: &mut AsyncApp) -> Result<Option<&'static str>, NotAsked> {
    loop {
        let question = Question {
            title: t("save-failed"),
            message: why.clone().into(),
            choices: if elsewhere {
                vec![Choice::new("elsewhere", t("save-elsewhere"))]
            } else {
                vec![]
            },
        };
        if let Some(asked) = cx.update(|cx| ask_on_top(Some(parent), question, cx)) {
            match asked.await {
                Err(NotAsked::Busy | NotAsked::NoParent) => {}
                answer => return answer,
            }
        }
        cx.background_executor().timer(PATIENCE).await;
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

    #[cfg(feature = "test-support")]
    mod at_the_end {
        use super::*;

        struct Main;

        impl gpui::Render for Main {
            fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
                crate::frame::Frame::new("Main")
            }
        }

        /// A file on a server that doesn't answer. A test can't hold up the real writing, so only its end is played here.
        #[gpui::test]
        fn the_person_decides_about_a_file_that_takes_long(cx: &mut gpui::TestAppContext) {
            use gpui::AppContext;
            let cx = gpui::test_support::start(cx, gpui::theme::Look::new(gpui::theme::Accent::GRAPHITE), |_| {});
            let options = crate::frame::window_options();
            cx.update(|cx| drop(crate::windows::show("main", options, cx, |_, cx| cx.new(|_| Main))));
            cx.run_until_parked();
            let Some(main) = cx.read(|cx| crate::windows::get("main", cx)) else {
                panic!("no window")
            };
            let (writing, done) = oneshot::channel::<()>();
            let file = OnItsWay {
                done: done.shared(),
                failed: Rc::default(),
                written: Rc::default(),
            };
            cx.update(|cx| cx.default_global::<Running>().0.push(file));
            let end = || {
                let ended = Rc::<Cell<bool>>::default();
                let tell = ended.clone();
                cx.clone().update(|cx| crate::windows::end(cx, move |_| tell.set(true)));
                cx.executor().advance_clock(PATIENCE);
                cx.run_until_parked();
                let question = cx.read(|cx| crate::dialogs::blocking(main.window_id(), cx));
                (ended, question.map(|q| gpui::test_support::Page::new("question", q, &cx)))
            };
            // Escape: the program stays, and asks again the next time.
            for (key, ends) in [("escape", false), ("quit", true)] {
                let (ended, question) = end();
                assert!(!ended.get());
                let Some(question) = question else { panic!("nobody is asked") };
                if ends {
                    question.click(key)
                } else {
                    question.press(key)
                };
                cx.run_until_parked();
                assert_eq!(ended.get(), ends);
            }
            drop(writing);
            assert!(end().0.get(), "nothing is on its way any more");
        }

        /// Nobody can be asked then, and the file is waited for all the same.
        #[gpui::test]
        fn the_system_waits_for_a_file_that_is_being_written(cx: &mut gpui::TestAppContext) {
            let cx = gpui::test_support::start(cx, gpui::theme::Look::new(gpui::theme::Accent::GRAPHITE), |_| {});
            let there = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let ((writing, written), tell) = (oneshot::channel::<()>(), there.clone());
            let writes = cx.executor().spawn(async move {
                gpui::test_support::many_steps().await;
                tell.store(true, std::sync::atomic::Ordering::SeqCst);
                drop(writing);
            });
            writes.detach();
            // The person hasn't heard of it yet, so it stays on its way.
            let (_told, done) = oneshot::channel::<()>();
            let file = OnItsWay {
                done: done.shared(),
                failed: Rc::default(),
                written: Rc::new(RefCell::new(Some(written.shared()))),
            };
            cx.clone().update(|cx| {
                crate::ending::watch(cx);
                cx.default_global::<Running>().0.push(file);
            });
            cx.quit();
            assert!(there.load(std::sync::atomic::Ordering::SeqCst));
        }

        /// The person is impatient, and saves once more meanwhile.
        #[gpui::test]
        fn a_second_quit_joins_the_first(cx: &mut gpui::TestAppContext) {
            use gpui::AppContext;
            let cx = gpui::test_support::start(cx, gpui::theme::Look::new(gpui::theme::Accent::GRAPHITE), |_| {});
            let options = crate::frame::window_options();
            cx.update(|cx| drop(crate::windows::show("main", options, cx, |_, cx| cx.new(|_| Main))));
            cx.run_until_parked();
            let save = || {
                let (writing, done) = oneshot::channel::<()>();
                let file = OnItsWay {
                    done: done.shared(),
                    failed: Rc::default(),
                    written: Rc::default(),
                };
                cx.clone().update(|cx| cx.default_global::<Running>().0.push(file));
                writing
            };
            let ended = Rc::<Cell<u32>>::default();
            let end = || {
                let tell = ended.clone();
                cx.clone().update(|cx| crate::windows::end(cx, move |_| tell.set(tell.get() + 1)));
                cx.run_until_parked();
            };
            let first = save();
            end();
            end();
            assert_eq!(ended.get(), 0, "a file is being written");
            let second = save();
            drop(first);
            cx.run_until_parked();
            assert_eq!(ended.get(), 0, "one that began later is being written");
            drop(second);
            cx.run_until_parked();
            assert_eq!(ended.get(), 1);
            // The program that stayed can be asked again.
            end();
            assert_eq!(ended.get(), 2);
        }
    }
}

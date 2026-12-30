//! The one end of the program. Every way out of it comes through here: Quit, the last window, a restart, an update, safe mode, and the system
//! that ends it. Each step runs once, in this order: the windows are asked, what changed is stored, files on their way are waited for, the
//! program's own last work runs, an update that waits is installed, and then the program goes or starts again.
//!
//! The system asks nobody and doesn't wait long, so there each step gets what time there is.

use crate::app::Program;
use crate::windows::Windows;
use crate::{layout, save, settings, updates};
use futures::future::{Either, LocalBoxFuture, Shared, join_all, select};
use futures::{FutureExt, channel::oneshot};
use gpui::{App, AsyncApp, QuitMode, Result, SharedString, Task};
use paddock_updater::ExitAction;
use std::rc::{Rc, Weak};
use std::time::Duration;

/// So long the system's end is held up for what is being stored. Windows ends a program after five seconds, whatever it is doing.
const LITTLE: Duration = Duration::from_secs(2);

/// Why the program ends.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Way {
    Quit,
    Restart,
    /// "Restart to update".
    Update,
    /// Into safe mode or out of it.
    SafeMode,
    /// The system ends the program. `waits`: it lets the program take its time.
    System {
        waits: bool,
    },
}

/// What becomes of an update that is ready.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Install {
    /// None is there that the person wants now.
    Nothing,
    Quietly,
    /// The new version starts afterwards.
    AndStart,
    /// Not in this end, for this reason.
    Later(&'static str),
    /// The person asked for just that, and it can't be: the program stays.
    Refused,
}

/// `ended`: everything that must end before an install has ended. `waits`: the person wants the update at the next quit.
fn install(way: Way, ended: bool, waits: bool) -> Install {
    match (way, ended, waits) {
        (Way::Update, true, _) => Install::AndStart,
        (Way::Update, false, _) => Install::Refused,
        (_, _, false) => Install::Nothing,
        (Way::SafeMode, _, _) => Install::Later("safe mode is for this version"),
        (Way::System { waits: false }, _, _) => Install::Later("the system gives little time"),
        (_, false, _) => Install::Later("something didn't end in time"),
        (Way::Restart, true, _) => Install::AndStart,
        (Way::Quit | Way::System { waits: true }, true, _) => Install::Quietly,
    }
}

/// What the program does as its last work.
pub struct LastWork {
    /// So long the program waits for it.
    pub limit: Duration,
    /// Ends when it is done. When the system ends the program, only work that runs in the background goes on.
    pub task: Task<Result<()>>,
    /// Hears why it failed or didn't end in time, and the program stays. Without it, and when the system ends the program, only the log says
    /// so.
    pub if_not: Option<IfNot>,
}

/// See [`LastWork::if_not`].
pub type IfNot = Box<dyn FnOnce(anyhow::Error, &mut App)>;

type Work = (SharedString, Rc<dyn Fn(&mut App) -> LastWork>);

/// What the end remembers.
#[derive(Default)]
pub(crate) struct Ending {
    /// Holds something while an end is under way.
    now: Weak<()>,
    /// It came to its last step, so the system's quit that follows has nothing to do.
    over: bool,
    /// Ends when the installer does.
    installing: Option<Shared<oneshot::Receiver<()>>>,
    work: Vec<Work>,
    watches: bool,
}

fn ending(cx: &mut App) -> &mut Ending {
    &mut cx.default_global::<Windows>().ending
}

/// Work that must end before the program does. It runs with and without a window, after the last question that can keep the program open and
/// before an update is installed or the program starts again. Ends that join run it once; after one that stayed it runs again. A work of the
/// same name takes the place of the one before.
pub fn before_end(name: impl Into<SharedString>, cx: &mut App, work: impl Fn(&mut App) -> LastWork + 'static) {
    let name = name.into();
    let all = &mut ending(cx).work;
    all.retain(|(known, _)| *known != name);
    all.push((name, Rc::new(work)));
    watch(cx);
}

/// Lets the system's end come through here as well. It does nothing the second time.
pub(crate) fn watch(cx: &mut App) {
    if std::mem::replace(&mut ending(cx).watches, true) {
        return;
    }
    if cfg!(not(target_os = "macos")) {
        // GPUI ends the program with its last window, and would ask nobody.
        cx.set_quit_mode(QuitMode::Explicit);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() && !crate::tray::is_there(cx) {
                quit(cx);
            }
        })
        .detach();
    }
    cx.on_app_quit(|cx| {
        by_the_system(cx);
        async {}
    })
    .detach();
}

/// Ends the program with `then`, once every window may close ([`crate::windows::before_close`]), every file that is being saved
/// ([`crate::save`]) is there, every change of a setting and of the layout is stored, and the program's last work ([`before_end`]) is done. An
/// update that waits for the end is installed then. When one window stays, or the person doesn't want to lose what can't be stored, nothing
/// happens. While one end is under way, another joins it: it does nothing of its own.
pub fn end(cx: &mut App, then: impl FnOnce(&mut App) + 'static) {
    end_as(Way::Quit, cx, then);
}

/// Ends the program as [`end`] does. Use it in the place of GPUI's `App::quit`, which asks no window. No lint can say so: GPUI's own macro for
/// tests calls that one.
pub fn quit(cx: &mut App) {
    end(cx, |cx| cx.quit());
}

pub(crate) fn end_as(way: Way, cx: &mut App, then: impl FnOnce(&mut App) + 'static) {
    watch(cx);
    let ending = ending(cx);
    if ending.now.upgrade().is_some() {
        return log::info!("the program is ending already");
    }
    let under_way = Rc::new(());
    (ending.now, ending.over) = (Rc::downgrade(&under_way), false);
    log::info!("the program is to end: {way:?}");
    cx.spawn(async move |cx| {
        let goes = steps(way, cx).await;
        drop(under_way);
        cx.update(|cx| match goes {
            Goes::Stays => log::info!("the program stays"),
            Goes::Ends => {
                ending_is_over(cx);
                then(cx);
            }
            Goes::Quits => {
                ending_is_over(cx);
                cx.quit();
            }
        });
    })
    .detach();
}

fn ending_is_over(cx: &mut App) {
    ending(cx).over = true;
}

enum Goes {
    Stays,
    /// As whoever asked for the end wants it.
    Ends,
    /// Something else starts the program again.
    Quits,
}

async fn steps(way: Way, cx: &mut AsyncApp) -> Goes {
    if !crate::windows::may_all_close(cx).await || !stored(cx).await {
        return Goes::Stays;
    }
    let Some(ended) = work(cx).await else { return Goes::Stays };
    let waits = cx.update(|cx| updates::waits(cx));
    match install(way, ended, waits) {
        Install::Nothing => return Goes::Ends,
        Install::Later(why) => {
            say_later(why);
            return Goes::Ends;
        }
        Install::Refused => {
            cx.update(updates::refuse);
            return Goes::Stays;
        }
        Install::Quietly => {}
        Install::AndStart => {
            if !cx.update(updates::prepare) {
                return if way == Way::Update { Goes::Stays } else { Goes::Ends };
            }
        }
    }
    let (done, installed) = oneshot::channel::<()>();
    let installing = cx.update(|cx| {
        ending(cx).installing = Some(installed.shared());
        // An installer may end the program itself, and that is no crash.
        Program::is_done(cx);
        updates::installer(cx)
    });
    let did = cx
        .background_executor()
        .spawn(async move {
            let did = installing();
            drop(done);
            did
        })
        .await;
    // The windows worked meanwhile, and the person may have saved a file.
    if cx.update(save::is_running) && !stored(cx).await {
        return Goes::Stays;
    }
    match did {
        // There the installer starts the new version.
        ExitAction::Installed { relaunch: true } if cfg!(windows) => Goes::Quits,
        _ => Goes::Ends,
    }
}

/// Stores what changed and waits for files. False: the person wants to stay.
async fn stored(cx: &mut AsyncApp) -> bool {
    cx.update(|cx| settings::settled(cx)).await;
    // A file that is saved notes its folder in the layout, so the layout is last. A new file may have begun by then.
    loop {
        if !save::may_end(cx).await || !layout::may_end(cx).await {
            return false;
        }
        if !cx.update(save::is_running) {
            return true;
        }
    }
}

/// Whether the program's last work has ended. `None`: the program stays because of it.
async fn work(cx: &mut AsyncApp) -> Option<bool> {
    let begun = cx.update(begin);
    let runs = begun.into_iter().map(|(name, LastWork { limit, task, if_not })| {
        let limit = cx.background_executor().timer(limit);
        async move {
            let why = match select(task, limit).await {
                Either::Left((done, _)) => done.err(),
                Either::Right(_) => Some(anyhow::anyhow!("it didn't end in time")),
            };
            if let Some(why) = &why {
                log::error!("{name}, the last work of the program: {why:#}");
            }
            why.map(|why| (why, if_not))
        }
    });
    let failed: Vec<_> = join_all(runs).await.into_iter().flatten().collect();
    let all = failed.is_empty();
    let stays: Vec<_> = failed.into_iter().filter_map(|(why, if_not)| Some((why, if_not?))).collect();
    if stays.is_empty() {
        return Some(all);
    }
    cx.update(|cx| stays.into_iter().for_each(|(why, if_not)| if_not(why, cx)));
    None
}

fn begin(cx: &mut App) -> Vec<(SharedString, LastWork)> {
    let all = ending(cx).work.clone();
    all.into_iter()
        .map(|(name, work)| {
            log::info!("{name}: the last work of the program begins");
            (name, work(cx))
        })
        .collect()
}

fn say_later(why: &str) {
    log::warn!("the update that is ready isn't installed at this end: {why}. It is offered again");
}

/// The Dock's "Quit", and the end of the session. GPUI calls this once, and the program ends when it returns; nobody can be asked.
fn by_the_system(cx: &mut App) {
    if ending(cx).over {
        return;
    }
    // macOS waits for a program that is ending, and breaks off the log-out when it takes too long.
    let way = Way::System {
        waits: cfg!(target_os = "macos"),
    };
    log::info!("the program ends: {way:?}");
    // What an end that is under way has begun isn't begun again. Its installer is waited for: half a program is worse than a late end.
    let (busy, installing) = (ending(cx).now.upgrade().is_some(), ending(cx).installing.clone());
    crate::windows::finish_now(cx);
    let mut patience = LITTLE;
    let mut last: Vec<LocalBoxFuture<'static, ()>> = vec![
        settings::settled(cx).boxed_local(),
        layout::settled(cx).boxed_local(),
        save::written(cx).boxed_local(),
    ];
    if !busy {
        for (name, LastWork { limit, task, .. }) in begin(cx) {
            if way == (Way::System { waits: true }) {
                patience = patience.max(limit);
            }
            last.push(
                async move {
                    if let Err(e) = task.await {
                        log::error!("{name}, the last work of the program: {e:#}");
                    }
                }
                .boxed_local(),
            );
        }
    }
    let ended = cx.foreground_executor().block_with_timeout(patience, join_all(last)).is_ok();
    if !ended {
        log::error!("the system ends the program while something is still being stored or ended");
    }
    if let Some(installing) = installing {
        // Its end is all that counts; the updater notes how it went.
        let _ = cx.foreground_executor().block_on(installing);
    }
    match install(way, ended && !busy, updates::waits(cx)) {
        Install::Quietly => {
            Program::is_done(cx);
            updates::installer(cx)();
        }
        Install::Later(why) => say_later(why),
        Install::Nothing | Install::AndStart | Install::Refused => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every way, with and without something that didn't end, with and without an update for the next quit.
    #[test]
    fn what_becomes_of_an_update() {
        let late = Install::Later("something didn't end in time");
        let safe = Install::Later("safe mode is for this version");
        let short = Install::Later("the system gives little time");
        let nothing = Install::Nothing;
        // In this order: ended and waits; not ended and waits; ended; not ended.
        for (way, becomes) in [
            (Way::Quit, [Install::Quietly, late, nothing, nothing]),
            (Way::Restart, [Install::AndStart, late, nothing, nothing]),
            (
                Way::Update,
                [Install::AndStart, Install::Refused, Install::AndStart, Install::Refused],
            ),
            (Way::SafeMode, [safe, safe, nothing, nothing]),
            (Way::System { waits: true }, [Install::Quietly, late, nothing, nothing]),
            (Way::System { waits: false }, [short, short, nothing, nothing]),
        ] {
            let all = [(true, true), (false, true), (true, false), (false, false)];
            assert_eq!(all.map(|(ended, waits)| install(way, ended, waits)), becomes, "{way:?}");
        }
    }
}

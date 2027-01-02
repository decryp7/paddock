//! The one end of the program. Every way out of it comes through here: Quit, the last window, a restart, an update, safe mode, and the system
//! that ends it. All of them take the same [`Step`]s, and [`next`] alone says which one follows. The windows work during the program's last
//! work and during an install, so what the person does then is stored after each of the two.
//!
//! The system asks nobody and doesn't wait long. There each step takes what time there is, and what an end that is under way has begun is
//! waited for and not begun again.
//!
//! What waits for the disk goes through [`store`] or [`store_now`]. They take their time from one [`Budget`], so an end is over soon also when
//! the disk doesn't answer.

use crate::app::Program;
use crate::dock::Agreed;
use crate::windows::{self, By, Windows};
use crate::{dialogs, keeping, save, settings, updates};
use futures::future::{Either, LocalBoxFuture, Shared, join_all, select};
use futures::{FutureExt, channel::oneshot};
use gpui::{App, AppContext, AsyncApp, QuitMode, Result, SharedString, Task};
use paddock_updater::ExitAction;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// So long the system's end is held up for what is being stored. Windows ends a program after five seconds, whatever it is doing.
const LITTLE: Duration = Duration::from_secs(2);

/// So long an end waits for the disk, all its steps together, before it asks the person. One that slept needs some seconds.
const UNTIL_ASKED: Duration = Duration::from_secs(10);

/// What is left of the time in which an end waits for the disk. Work and an install don't count: they have limits of their own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Budget {
    left: Duration,
    /// Whether the person can still be asked about what isn't stored. Not when they gave it up, or the system ends the program.
    asks: bool,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            left: UNTIL_ASKED,
            asks: true,
        }
    }
}

impl Budget {
    /// [`LITTLE`] is kept back for all that comes after the question, however long the disk took before.
    fn give_up() -> Self {
        Self { left: LITTLE, asks: false }
    }

    /// Nobody can be asked from here on. The second time it gives nothing more.
    fn last(self) -> Self {
        if self.asks { Self::give_up() } else { self }
    }

    fn spend(&mut self, time: Duration) {
        self.left = self.left.saturating_sub(time);
    }
}

/// Something that is being stored. It goes on by itself. Only [`store`] and [`store_now`] wait for it, and they take a budget.
pub(crate) struct Stores {
    what: SharedString,
    ends: Shared<LocalBoxFuture<'static, ()>>,
}

impl Stores {
    /// `what` is for the log.
    pub(crate) fn new(what: impl Into<SharedString>, ends: impl Future<Output = ()> + 'static, cx: &mut App) -> Self {
        let what = what.into();
        let ends = if is_stuck(&what, cx) {
            std::future::pending().boxed_local()
        } else {
            ends.boxed_local()
        };
        Self { what, ends: ends.shared() }
    }

    /// What `write` does, beside the main thread. It is done also when nobody waits for it any more.
    pub(crate) fn by(what: &'static str, write: impl FnOnce() + Send + 'static, cx: &mut App) -> Self {
        if is_stuck(what, cx) {
            return Self::new(what, std::future::pending(), cx);
        }
        let (done, ends) = oneshot::channel::<()>();
        cx.background_spawn(async move {
            let _done = done;
            write();
        })
        .detach();
        Self::new(what, ends.map(drop), cx)
    }
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn is_stuck(what: &str, cx: &mut App) -> bool {
    ending(cx).stuck.contains(&what)
}

#[cfg(not(any(test, feature = "test-support")))]
pub(crate) fn is_stuck(_: &str, _: &mut App) -> bool {
    false
}

/// From now on this isn't stored any more, as on a disk that doesn't answer: "settings", "layout", "files", "messages", "running mark" or
/// what [`crate::keeping::keep`] has under this name.
#[cfg(any(test, feature = "test-support"))]
pub fn pretend_stuck(what: &'static str, cx: &mut App) {
    ending(cx).stuck.push(what);
}

/// What this end didn't store in time.
#[cfg(any(test, feature = "test-support"))]
pub fn not_stored(cx: &mut App) -> Vec<SharedString> {
    ending(cx).late.clone()
}

/// Waits for all of them, as long as the budget lasts. Gives those for which the time was over first; the log names them too.
pub(crate) async fn store(all: Vec<Stores>, cx: &mut AsyncApp) -> Vec<SharedString> {
    let (began, over, ends) = cx.update(|cx| {
        let clock = cx.background_executor().clone();
        // clock: matter — the wait for what is being stored ends; the program then goes on ending, and the log names what isn't stored
        (clock.now(), clock.timer(ending(cx).budget.left), ends(&all, cx))
    });
    select(Box::pin(ends), over).await;
    cx.update(|cx| late(all, began, cx))
}

/// As [`store`], and holds the program up meanwhile: it goes when this returns, and nobody can be asked.
pub(crate) fn store_now(all: Vec<Stores>, cx: &mut App) -> bool {
    let began = cx.background_executor().now();
    let ending = ending(cx);
    if ending.budget.asks {
        // There is time again, and the disk may have woken.
        ending.late.clear();
    }
    ending.budget = ending.budget.last();
    let left = ending.budget.left;
    let ends = ends(&all, cx);
    wait(left, ends, cx);
    late(all, began, cx).is_empty()
}

/// What is worth waiting for. When nobody is asked any more, what was late before would only take the time of what comes after it.
fn ends(all: &[Stores], cx: &mut App) -> impl Future + use<> {
    let ending = ending(cx);
    let worth = |s: &&Stores| ending.budget.asks || !ending.late.contains(&s.what);
    join_all(all.iter().filter(worth).map(|s| s.ends.clone()).collect::<Vec<_>>())
}

/// Those that haven't ended, and notes them.
fn late(all: Vec<Stores>, began: Instant, cx: &mut App) -> Vec<SharedString> {
    let took = cx.background_executor().now().saturating_duration_since(began);
    ending(cx).budget.spend(took);
    let late = all.into_iter().filter(|s| s.ends.clone().now_or_never().is_none());
    let late: Vec<_> = late.map(|s| s.what).collect();
    if !late.is_empty() {
        log::error!("not stored in time, after a wait of {took:?}: {}", late.join(", "));
    }
    for what in &late {
        let known = &mut ending(cx).late;
        if !known.contains(what) {
            known.push(what.clone());
        }
    }
    late
}

/// Whether the person can be asked about what isn't stored.
pub(crate) fn may_ask(cx: &mut App) -> bool {
    ending(cx).budget.asks
}

/// The person wants to end without what isn't stored.
pub(crate) fn give_up(cx: &mut App) {
    ending(cx).budget = Budget::give_up();
}

/// The person wants it to be tried again.
pub(crate) fn again(cx: &mut App) {
    ending(cx).budget = Budget::default();
    ending(cx).late.clear();
}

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

impl Way {
    fn out(self) -> Out {
        match self {
            Self::Quit => Out::Quit,
            Self::Restart => Out::Restart,
            Self::Update => Out::RestartToUpdate,
            Self::SafeMode => Out::RestartForSafeMode,
            Self::System { .. } => Out::SystemEnds,
        }
    }
}

/// How the program goes, for its last work ([`LastWork::if_ends`]). What is different for one of them stands in one `match` without a `_`: then
/// a new way out doesn't compile until each program has an answer for it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Out {
    /// The person quits. An update that waited for this may have been installed.
    Quit,
    /// The program starts again, for a setting. That may be the new version of an update that waited.
    Restart,
    /// The new version of an update starts.
    RestartToUpdate,
    /// The program starts again, in safe mode or as usual after it.
    RestartForSafeMode,
    /// The system ends the program, and gives it little time.
    SystemEnds,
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
        (_, false, _) => Install::Later("something of the program may still run"),
        (Way::Restart, true, _) => Install::AndStart,
        (Way::Quit | Way::System { waits: true }, true, _) => Install::Quietly,
    }
}

/// Where the end is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Step {
    /// The program runs, and nobody wants it to end.
    #[default]
    Runs,
    /// Each window is asked whether it may close.
    Asks,
    /// Settings, layout and files on their way.
    Stores,
    /// The last work of the program ([`before_end`]).
    Works,
    StoresAfterWork,
    Installs,
    StoresAfterInstall,
    /// The program goes, or starts again.
    Over,
}

/// What brings the end on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Event {
    /// Somebody wants the program to end.
    Quits,
    SystemEnds,
    /// The step is done.
    Done,
    /// The step is done, and something that belongs to the program runs on, as it is meant to. Its files must not be replaced.
    RunsOn,
    /// Something of the step failed or didn't end in time, and the end goes on.
    NotAll,
    /// The person or the program's last work wants to stay.
    Stays,
}

/// The one list of the steps. The second value: everything so far has ended as it should. The third says what becomes of an update, once that
/// is decided.
fn next((at, all): (Step, bool), event: Event, way: Way, waits: bool) -> (Step, bool, Option<Install>) {
    let ended = all && event == Event::Done;
    let step = match (at, event) {
        // Another end joins the one that is under way.
        (Step::Runs | Step::Over, Event::Quits) => return (Step::Asks, true, None),
        // Nothing is asked any more, but what was typed since is stored. Half an install is worse than a late end.
        (Step::Installs | Step::Over, Event::SystemEnds) | (_, Event::Quits) => return (at, all, None),
        (_, Event::SystemEnds) => return (Step::Asks, true, None),
        (Step::Over, _) => return (Step::Over, all, None),
        (Step::Runs, _) | (_, Event::Stays) => return (Step::Runs, true, None),
        (Step::Asks, _) => Step::Stores,
        (Step::Stores, _) => Step::Works,
        (Step::Works, _) => Step::StoresAfterWork,
        (Step::StoresAfterWork, _) => {
            let install = install(way, ended, waits);
            let step = match install {
                Install::Nothing | Install::Later(_) => Step::Over,
                Install::Refused => Step::Runs,
                Install::Quietly | Install::AndStart => Step::Installs,
            };
            return (step, ended, Some(install));
        }
        (Step::Installs, _) => Step::StoresAfterInstall,
        (Step::StoresAfterInstall, _) => Step::Over,
    };
    (step, ended, None)
}

/// What the program does as its last work.
pub struct LastWork {
    /// So long the program waits for it.
    pub limit: Duration,
    /// Ends when it is done, and says what still runs. When the system ends the program, only work that runs in the background goes on.
    pub task: Task<Result<Ended>>,
    /// The program stays when the work fails or doesn't end in time. Without that, and when the system ends the program, only the log says so.
    pub must_end: bool,
    /// Hears that the program stays although the work was begun: because of it, or because the person wanted to stay after all. What the work
    /// has ended can be started again here.
    pub if_stays: Option<IfStays>,
    /// Runs at every end, whichever way: nobody can stay any more, and the program goes or starts again only after it. What can't be taken back
    /// belongs here. All of these run at once and share one time, the longest limit among them; one that is late holds up no other.
    /// When the system ends the program, only work that runs in the background goes on.
    pub if_ends: Option<IfEnds>,
}

/// See [`LastWork::if_stays`].
pub type IfStays = Box<dyn FnOnce(Worked, &mut App)>;

/// See [`LastWork::if_ends`].
pub type IfEnds = Box<dyn FnOnce(Out, &mut App) -> Task<()>>;

/// What comes after the program's last work.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Follows {
    /// The program goes, or starts again as it is.
    Nothing,
    /// An update takes the place of the program's files. Everything that runs from them must end first ([`Ended::Everything`]).
    AnUpdate,
}

/// What the program's last work left behind.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ended {
    /// It is proven that nothing runs any more that belongs to the program. Only then an update is installed.
    Everything,
    /// Something goes on as it is meant to, such as a service. No update is installed in this end.
    SomethingRunsOn,
}

/// How the program's last work ended.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Worked {
    /// As it should.
    Done(Ended),
    /// With this reason.
    Failed(SharedString),
    /// Not within its limit. It may still run.
    TooLate,
}

type Work = (SharedString, Rc<dyn Fn(Follows, &mut App) -> LastWork>);

/// Work that was begun. The system's end waits for the same one.
struct Begun {
    name: SharedString,
    limit: Duration,
    ends: Shared<LocalBoxFuture<'static, Worked>>,
    must_end: bool,
    if_stays: Option<IfStays>,
    if_ends: Option<IfEnds>,
    worked: Option<Worked>,
}

/// What the end remembers.
#[derive(Default)]
pub(crate) struct Ending {
    at: (Step, bool),
    /// Who asked for the end that is under way. `None`: somebody who works in the program, or nobody.
    by: Option<By>,
    /// The end that is under way, or the last one. It ends with the program.
    _runs: Option<Task<()>>,
    begun: Option<Vec<Begun>>,
    /// Ends when the installer does.
    installing: Option<Shared<oneshot::Receiver<()>>>,
    work: Vec<Work>,
    watches: bool,
    budget: Budget,
    /// What wasn't stored in time in this end.
    late: Vec<SharedString>,
    #[cfg(any(test, feature = "test-support"))]
    stuck: Vec<&'static str>,
}

impl Ending {
    pub(crate) fn asked(&self) -> Option<By> {
        self.by
    }
}

fn ending(cx: &mut App) -> &mut Ending {
    &mut cx.default_global::<Windows>().ending
}

/// Work that must end before the program does. It hears whether an update follows, and answers what still runs. It runs with and without a window, after the last question that can keep the program open and
/// before an update is installed or the program starts again. Ends that join run it once; after one that stayed it runs again. The program can
/// still stay after the work, when something of the person's can't be stored: see [`LastWork::if_stays`]. The windows work meanwhile: a typed
/// setting is stored after the work too, but a [`crate::settings::Part`] is told
/// ([`crate::settings::Part::take_over`]). [`crate::windows::before_close`] isn't asked again. A work of the same name takes the place of the
/// one before.
pub fn before_end(name: impl Into<SharedString>, cx: &mut App, work: impl Fn(Follows, &mut App) -> LastWork + 'static) {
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
    }
    crate::last_window::watch(cx);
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
    let by = windows::asked(cx);
    if !matches!(ending(cx).at.0, Step::Runs | Step::Over) {
        log::info!("the program is ending already");
        if let Some(by) = by {
            // Its question may stand behind another program since.
            ending(cx).by = Some(by);
            dialogs::to_front(by, cx);
        }
        return;
    }
    log::info!("the program is to end: {way:?}");
    let mut step = go(Event::Quits, way, cx);
    ending(cx).by = by;
    let runs = cx.spawn(async move |cx| {
        // The installer starts the new version.
        let mut starts_itself = false;
        // What the person gives up in the panels. An end that is called off leaves it alone.
        let mut agreed = Agreed::default();
        loop {
            let event = match step {
                Step::Asks => match crate::windows::may_all_close(cx).await {
                    Some(all) => {
                        agreed = all;
                        Event::Done
                    }
                    None => Event::Stays,
                },
                Step::Stores | Step::StoresAfterWork | Step::StoresAfterInstall => stays_unless(stored(cx).await),
                Step::Works => work(way, cx).await,
                Step::Installs => {
                    let did = install_beside(way, cx).await;
                    starts_itself = way == Way::Update && matches!(did, Some(ExitAction::Installed { relaunch: false }));
                    stays_unless(did.is_some() || way != Way::Update)
                }
                Step::Runs | Step::Over => break,
            };
            step = cx.update(|cx| go(event, way, cx));
        }
        if step == Step::Over {
            if let Some(stores) = cx.update(|cx| agreed.carry_out(cx).then(|| keeping::settled(cx))) {
                // When that isn't done in time, the text is there at the next start: nothing is lost.
                store(stores, cx).await;
            }
            let (limit, ends, left) = cx.update(|cx| at_the_end(way.out(), cx));
            // clock: matter — the program goes; the log says what wasn't done
            let limit = cx.background_executor().timer(limit);
            select(ends, limit).await;
            left.tell();
        }
        cx.update(|cx| match step {
            Step::Over if starts_itself => cx.quit(),
            Step::Over => then(cx),
            _ => log::info!("the program stays"),
        });
    });
    ending(cx)._runs = Some(runs);
}

fn stays_unless(goes: bool) -> Event {
    if goes { Event::Done } else { Event::Stays }
}

/// Brings the end to its next step.
fn go(event: Event, way: Way, cx: &mut App) -> Step {
    let waits = updates::waits(cx);
    let ending = ending(cx);
    let (step, all, install) = next(ending.at, event, way, waits);
    ending.at = (step, all);
    let mut begun = None;
    if event == Event::Quits && step == Step::Asks || step == Step::Runs {
        // What belongs to the end before is no answer for the next one.
        (begun, ending.installing) = (ending.begun.take(), None);
        ending.budget = Budget::default();
        ending.late.clear();
        ending.by = None;
    }
    let begun = begun.filter(|_| step == Step::Runs);
    log::info!("the end of the program: {event:?}, so {step:?}");
    if let Some(Install::Later(why)) = install {
        log::warn!("the update that is ready isn't installed at this end: {why}. It is offered again");
    }
    if install == Some(Install::Refused) {
        updates::refuse(cx);
    }
    for Begun { if_stays, worked, .. } in begun.into_iter().flatten() {
        if let Some(tell) = if_stays {
            tell(worked.unwrap_or(Worked::TooLate), cx);
        }
    }
    step
}

/// Stores what changed and waits for files. False: the person wants to stay.
async fn stored(cx: &mut AsyncApp) -> bool {
    // A file that is saved notes its folder in the layout, so what is kept is last. A new file may have begun by then.
    loop {
        if !save::may_end(cx).await || !keeping::may_end(cx).await {
            return false;
        }
        if !cx.update(save::is_running) {
            return true;
        }
    }
}

/// Whose [`LastWork::if_ends`] hasn't ended yet.
struct Left(Rc<RefCell<Vec<SharedString>>>);

impl Left {
    fn tell(&self) {
        for name in self.0.borrow().iter() {
            log::error!("{name}: what it does at the end of the program was not done in time");
        }
    }
}

/// Begins what runs at every end ([`LastWork::if_ends`]), once: the time for all of it, its end, and who is late.
fn at_the_end(out: Out, cx: &mut App) -> (Duration, LocalBoxFuture<'static, ()>, Left) {
    let all = ending(cx).begun.iter_mut().flatten();
    let all: Vec<_> = all.filter_map(|b| Some((b.name.clone(), b.limit, b.if_ends.take()?))).collect();
    let limit = all.iter().map(|(_, limit, _)| *limit).max().unwrap_or_default();
    let left: Rc<RefCell<Vec<_>>> = Rc::new(RefCell::new(all.iter().map(|(name, ..)| name.clone()).collect()));
    let all = all.into_iter().map(|(name, _, does)| {
        log::info!("{name}: nobody can stay any more ({out:?})");
        let (ends, left) = (does(out, cx), left.clone());
        async move {
            ends.await;
            left.borrow_mut().retain(|known| *known != name);
        }
    });
    let all = join_all(all.collect::<Vec<_>>()).map(drop).boxed_local();
    (limit, all, Left(left))
}

/// Begins the program's last work, once.
fn begin(way: Way, cx: &mut App) -> &mut Vec<Begun> {
    if ending(cx).begun.is_none() {
        let all = ending(cx).work.clone();
        let follows = match install(way, true, updates::waits(cx)) {
            Install::Quietly | Install::AndStart => Follows::AnUpdate,
            Install::Nothing | Install::Later(_) | Install::Refused => Follows::Nothing,
        };
        let begun = all.into_iter().map(|(name, work)| {
            log::info!("{name}: the last work of the program begins, and {follows:?} comes after it");
            let LastWork {
                limit,
                task,
                must_end,
                if_stays,
                if_ends,
            } = work(follows, cx);
            let ends = async move {
                match task.await {
                    Ok(ended) => Worked::Done(ended),
                    Err(e) => Worked::Failed(format!("{e:#}").into()),
                }
            };
            Begun {
                name,
                limit,
                ends: ends.boxed_local().shared(),
                must_end,
                if_stays,
                if_ends,
                worked: None,
            }
        });
        let begun = begun.collect();
        ending(cx).begun = Some(begun);
    }
    ending(cx).begun.get_or_insert_default()
}

/// Notes how the last work ended.
fn worked(all: Vec<Worked>, way: Way, cx: &mut App) -> Event {
    let mut event = Event::Done;
    for (begun, worked) in begin(way, cx).iter_mut().zip(all) {
        event = match &worked {
            Worked::Done(Ended::Everything) => event,
            Worked::Done(Ended::SomethingRunsOn) => {
                log::info!("{}: something runs on after the program", begun.name);
                if event == Event::Done { Event::RunsOn } else { event }
            }
            Worked::Failed(_) | Worked::TooLate => {
                log::error!("{}, the last work of the program: {worked:?}", begun.name);
                if begun.must_end || event == Event::Stays {
                    Event::Stays
                } else {
                    Event::NotAll
                }
            }
        };
        begun.worked = Some(worked);
    }
    event
}

async fn work(way: Way, cx: &mut AsyncApp) -> Event {
    let all: Vec<_> = cx.update(|cx| begin(way, cx).iter().map(|b| (b.ends.clone(), b.limit)).collect());
    let all = all.into_iter().map(|(ends, limit)| {
        // clock: matter — the program's own limit for its last work is over; the log names it, and the program ends, or stays when this work must be done
        let limit = cx.background_executor().timer(limit);
        async move {
            match select(ends, limit).await {
                Either::Left((worked, _)) => worked,
                Either::Right(_) => Worked::TooLate,
            }
        }
    });
    let all = join_all(all).await;
    cx.update(|cx| worked(all, way, cx))
}

/// Installs the update while the windows go on. `None`: it isn't ready any more.
async fn install_beside(way: Way, cx: &mut AsyncApp) -> Option<ExitAction> {
    // An installer may end the program itself, and that is no crash.
    let done_mark = cx.update(|cx| {
        // The new version is wanted now, and not at some later start.
        if way != Way::Quit && !updates::prepare(cx) {
            return None;
        }
        Some(Program::is_done(cx))
    })?;
    store(done_mark, cx).await;
    // Only now, and at once with its begin: the system's end waits for what is announced here, while this task stands still.
    let (done, installed) = oneshot::channel::<()>();
    let installs = cx.update(|cx| {
        ending(cx).installing = Some(installed.shared());
        updates::installer(cx)
    });
    let did = cx.background_executor().spawn(async move {
        let _done = done;
        installs()
    });
    Some(did.await)
}

/// How long the last work may hold up the system's end. Where the system doesn't wait, storing and work share what is `left`. Where it waits,
/// work has its own time and takes nothing from what comes after it.
fn may_work(waits: bool, left: Duration, limits: impl Iterator<Item = Duration>) -> Duration {
    if waits {
        limits.max().unwrap_or_default().max(LITTLE)
    } else {
        left
    }
}

/// Holds the program up until this has ended. False: the time was over first.
fn wait(limit: Duration, ends: impl Future, cx: &App) -> bool {
    // clock: matter — the program stops holding itself up and ends; the person sees nothing more, and the log says what wasn't done.
    // The timer is what a test's clock knows of. No timer is needed for a real end.
    let over = cx.background_executor().timer(limit);
    let first = select(Box::pin(ends), over);
    let first = cx.foreground_executor().block_with_timeout(limit, first);
    // conformance: dropped-error — the only failure is that the time was over, which is the answer false
    matches!(first, Ok(Either::Left(_)))
}

/// The Dock's "Quit", and the end of the session. GPUI calls this once, and the program ends when it returns; nobody can be asked.
fn by_the_system(cx: &mut App) {
    // macOS waits for a program that is ending, and breaks off the log-out when it takes too long.
    let waits = cfg!(target_os = "macos");
    let way = Way::System { waits };
    let mut step = go(Event::SystemEnds, way, cx);
    loop {
        let event = match step {
            Step::Asks => {
                crate::windows::finish_now(cx);
                Event::Done
            }
            Step::Stores | Step::StoresAfterWork | Step::StoresAfterInstall => {
                let files = save::written(cx);
                let mut all = vec![settings::settled(cx), Stores::new("files", files, cx)];
                all.extend(keeping::settled(cx));
                if store_now(all, cx) { Event::Done } else { Event::NotAll }
            }
            Step::Works => {
                let left = ending(cx).budget.last().left;
                let begun = begin(way, cx);
                let limit = may_work(waits, left, begun.iter().map(|b| b.limit));
                let ends: Vec<_> = begun.iter().map(|b| b.ends.clone()).collect();
                let began = cx.background_executor().now();
                // Each says for itself whether it ended.
                wait(limit, join_all(ends.clone()), cx);
                if !waits {
                    let took = cx.background_executor().now().saturating_duration_since(began);
                    ending(cx).budget.spend(took);
                }
                let ends = ends.into_iter().map(|e| e.now_or_never().unwrap_or(Worked::TooLate));
                match worked(ends.collect(), way, cx) {
                    // Nobody can stay now.
                    Event::Stays => Event::NotAll,
                    event => event,
                }
            }
            Step::Installs => {
                match ending(cx).installing.clone() {
                    // Its end is all that counts; the updater notes how it went.
                    Some(installing) => drop(cx.foreground_executor().block_on(installing)),
                    None if !waits => log::warn!("the update that is ready isn't installed at this end: the system gives little time"),
                    None => {
                        store_now(Program::is_done(cx), cx);
                        // The updater notes how it went.
                        updates::installer(cx)();
                    }
                }
                Event::Done
            }
            Step::Over => {
                let (limit, ends, left) = at_the_end(way.out(), cx);
                let limit = may_work(waits, ending(cx).budget.last().left, [limit].into_iter());
                if !wait(limit, ends, cx) {
                    left.tell();
                }
                return;
            }
            Step::Runs => return,
        };
        if event == Event::NotAll {
            log::error!("the system ends the program, and this step didn't end as it should: {step:?}");
        }
        step = go(event, way, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Step::{Asks, Installs, Over, Runs, Stores, StoresAfterInstall, StoresAfterWork, Works};
    #[cfg(feature = "test-support")]
    use std::sync::{Arc, Mutex};

    const STEPS: [Step; 8] = [Runs, Asks, Stores, Works, StoresAfterWork, Installs, StoresAfterInstall, Over];
    const WAYS: [Way; 6] = [
        Way::Quit,
        Way::Restart,
        Way::Update,
        Way::SafeMode,
        Way::System { waits: true },
        Way::System { waits: false },
    ];

    /// Each step with each event, at a quit with an update that waits for it. A step that doesn't run can't be done; it stays as it is.
    #[test]
    fn each_step_has_one_that_follows() {
        // In this order: somebody quits; the system ends the program; the step is done; not all of it; the person stays.
        for (at, follow) in [
            (Runs, [Asks, Asks, Runs, Runs, Runs]),
            (Asks, [Asks, Asks, Stores, Stores, Runs]),
            (Stores, [Stores, Asks, Works, Works, Runs]),
            (Works, [Works, Asks, StoresAfterWork, StoresAfterWork, Runs]),
            (StoresAfterWork, [StoresAfterWork, Asks, Installs, Over, Runs]),
            (Installs, [Installs, Installs, StoresAfterInstall, StoresAfterInstall, Runs]),
            (StoresAfterInstall, [StoresAfterInstall, Asks, Over, Over, Runs]),
            (Over, [Asks, Over, Over, Over, Over]),
        ] {
            let events = [Event::Quits, Event::SystemEnds, Event::Done, Event::NotAll, Event::Stays];
            // Without an update that has to wait for it, what runs on holds nothing up.
            assert_eq!(
                next((at, true), Event::RunsOn, Way::Quit, false).0,
                next((at, true), Event::Done, Way::Quit, false).0
            );
            assert_eq!(events.map(|e| next((at, true), e, Way::Quit, true).0), follow, "{at:?}");
        }
    }

    /// Whatever fails on the way: the program doesn't go before what the person did last is stored, and no update is installed then.
    #[test]
    fn no_way_goes_around_a_step() {
        let mut ends = 0;
        for way in WAYS {
            for waits in [true, false] {
                for fails in STEPS {
                    let (mut at, mut seen) = ((Asks, true), vec![]);
                    while !matches!(at.0, Runs | Over) {
                        seen.push(at.0);
                        let event = if at.0 == fails { Event::NotAll } else { Event::Done };
                        let (step, all, _) = next(at, event, way, waits);
                        at = (step, all);
                    }
                    let what = format!("{way:?}, waits {waits}, {fails:?} fails: {seen:?}");
                    assert_eq!(seen[..4], [Asks, Stores, Works, StoresAfterWork], "{what}");
                    let early = STEPS[..5].contains(&fails) && fails != Runs;
                    assert!(!(early && seen.contains(&Installs)), "{what}");
                    assert_eq!(at.0 == Runs, way == Way::Update && early, "{what}");
                    assert!(matches!(seen.last(), Some(StoresAfterWork | StoresAfterInstall)), "{what}");
                    ends += 1;
                }
            }
        }
        assert_eq!(ends, 96);
    }

    /// Every way, with and without something that didn't end, with and without an update for the next quit.
    #[test]
    fn what_becomes_of_an_update() {
        let late = Install::Later("something of the program may still run");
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

    #[test]
    fn long_work_takes_no_time_from_what_comes_after_it() {
        let [none, one, five] = [0, 1, 5].map(Duration::from_secs);
        let table = [
            // Whether the system waits, what is left, the limits of the work, and the time it gets.
            (true, one, vec![], LITTLE),
            (true, one, vec![one], LITTLE),
            (true, none, vec![one, five], five),
            (false, one, vec![five], one),
            (false, none, vec![], none),
        ];
        for (waits, left, limits, gets) in table {
            assert_eq!(may_work(waits, left, limits.into_iter()), gets, "waits: {waits}, left: {left:?}");
        }
    }

    /// The steps share one time, whatever they are. After the question, and when the system ends the program, a little is left for all.
    #[test]
    fn all_that_is_stored_shares_one_time() {
        let of = |left, asks| Budget {
            left: Duration::from_secs(left),
            asks,
        };
        let mut budget = Budget::default();
        budget.spend(Duration::from_secs(9));
        assert_eq!(budget, of(1, true));
        budget.spend(Duration::from_secs(9));
        assert_eq!(budget, of(0, true));
        assert_eq!(budget.last(), of(2, false), "a slow disk leaves the mark its time");
        let mut budget = Budget::give_up();
        budget.spend(Duration::from_secs(1));
        assert_eq!(budget.last(), of(1, false), "the second time it is asked for, no more is left");
    }

    /// Each way out does what belongs to every end, and hears which way it is: after the work, and before the program goes or starts again. One
    /// that hangs takes nothing from the next. The update's own way needs an update: its row stands with the tests of updates.
    #[cfg(feature = "test-support")]
    #[gpui::test]
    #[expect(clippy::unwrap_used, reason = "a test ends at its first fault")]
    fn every_way_out_does_what_belongs_to_an_end(test: &mut gpui::TestAppContext) {
        for (way, out) in [
            (Way::Quit, Out::Quit),
            (Way::Restart, Out::Restart),
            (Way::SafeMode, Out::RestartForSafeMode),
            (Way::System { waits: true }, Out::SystemEnds),
        ] {
            let seen = Arc::<Mutex<Vec<String>>>::default();
            let (cx, limit) = (test.new_app(), Duration::from_secs(5));
            cx.executor().set_block_on_ticks(usize::MAX..=usize::MAX);
            cx.update(|cx| {
                for (name, hangs) in [("hangs", true), ("agent", false)] {
                    let seen = seen.clone();
                    before_end(name, cx, move |_, _| {
                        seen.lock().unwrap().push(format!("{name} works"));
                        let seen = seen.clone();
                        LastWork {
                            limit,
                            task: Task::ready(Ok(Ended::SomethingRunsOn)),
                            must_end: false,
                            if_stays: None,
                            if_ends: Some(Box::new(move |out, cx| {
                                let clock = cx.background_executor().clone();
                                cx.background_spawn(async move {
                                    if hangs {
                                        std::future::pending::<()>().await;
                                    }
                                    // clock: data — the work takes a while on GPUI's clock, which only the test moves on
                                    clock.timer(Duration::from_secs(1)).await;
                                    seen.lock().unwrap().push(format!("{name} ends: {out:?}"));
                                })
                            })),
                        }
                    });
                }
            });
            if matches!(way, Way::System { .. }) {
                cx.update(by_the_system);
                seen.lock().unwrap().push("goes".into());
            } else {
                let tell = seen.clone();
                cx.update(|cx| end_as(way, cx, move |_| tell.lock().unwrap().push("goes".into())));
                cx.run_until_parked();
                for _ in 0..2 {
                    assert!(!seen.lock().unwrap().contains(&"goes".into()), "{way:?}: one is not done yet");
                    cx.executor().advance_clock(limit / 2);
                    cx.run_until_parked();
                }
            }
            let wanted = [
                "hangs works".into(),
                "agent works".into(),
                format!("agent ends: {out:?}"),
                "goes".into(),
            ];
            assert_eq!(*seen.lock().unwrap(), wanted, "{way:?}");
        }
    }

    /// The log says of each work how it ended.
    #[cfg(feature = "test-support")]
    #[gpui::test]
    fn a_late_work_leaves_the_others_their_end(cx: &mut gpui::TestAppContext) {
        cx.executor().set_block_on_ticks(usize::MAX..=usize::MAX);
        cx.update(|cx| {
            for (name, late) in [("agent", false), ("service", true)] {
                before_end(name, cx, move |_, cx| LastWork {
                    limit: LITTLE,
                    task: cx.background_executor().spawn(async move {
                        if late {
                            std::future::pending().await
                        } else {
                            Ok(Ended::Everything)
                        }
                    }),
                    must_end: false,
                    if_stays: None,
                    if_ends: None,
                });
            }
            by_the_system(cx);
            let ended: Vec<_> = begin(Way::Quit, cx).iter().map(|b| b.worked.clone()).collect();
            assert_eq!(ended, [Some(Worked::Done(Ended::Everything)), Some(Worked::TooLate)]);
        });
    }

    /// The program stayed, because the installer failed. The next end installs, and doesn't wait for the one before.
    #[cfg(feature = "test-support")]
    #[gpui::test]
    fn an_end_that_failed_leaves_nothing_for_the_next(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let (_, installed) = oneshot::channel::<()>();
            let ending = ending(cx);
            (ending.at, ending.installing) = ((Installs, true), Some(installed.shared()));
            assert_eq!(go(Event::Stays, Way::Update, cx), Runs);
            assert!(super::ending(cx).installing.is_none());
        });
    }

    /// Half an install is worse than a late end.
    #[cfg(feature = "test-support")]
    #[gpui::test]
    fn the_system_waits_for_an_installer(cx: &mut gpui::TestAppContext) {
        let there = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (done, installed) = oneshot::channel::<()>();
        let tell = there.clone();
        let installs = async move {
            gpui::test_support::many_steps().await;
            tell.store(true, std::sync::atomic::Ordering::SeqCst);
            drop(done);
        };
        cx.executor().spawn(installs).detach();
        cx.update(|cx| {
            watch(cx);
            let ending = ending(cx);
            (ending.at, ending.installing) = ((Installs, true), Some(installed.shared()));
        });
        cx.quit();
        assert!(there.load(std::sync::atomic::Ordering::SeqCst));
    }

    /// The disk woke when nobody waited any more. The time that the end keeps back is for what was late as well.
    #[cfg(feature = "test-support")]
    #[gpui::test]
    fn what_was_late_gets_the_time_that_is_kept_back(cx: &mut gpui::TestAppContext) {
        cx.executor().set_block_on_ticks(usize::MAX..=usize::MAX);
        cx.update(|cx| {
            let ending = ending(cx);
            ending.budget.left = Duration::ZERO;
            ending.late.push("running mark".into());
            let mark = super::Stores::by("running mark", || {}, cx);
            assert!(store_now(vec![mark], cx));
            assert!(not_stored(cx).is_empty());
        });
    }

    #[cfg(feature = "test-support")]
    #[gpui::test]
    fn what_nobody_waits_for_is_stored_all_the_same(cx: &mut gpui::TestAppContext) {
        let there = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let tell = there.clone();
        cx.update(|cx| {
            drop(super::Stores::by(
                "messages",
                move || tell.store(true, std::sync::atomic::Ordering::SeqCst),
                cx,
            ))
        });
        cx.run_until_parked();
        assert!(there.load(std::sync::atomic::Ordering::SeqCst));
    }
}

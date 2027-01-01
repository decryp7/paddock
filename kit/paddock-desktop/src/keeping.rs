//! What a program writes all the time, so that no end and no crash loses much: soon after a change, and before the program ends. The layout of
//! the windows is kept so, and so is whatever a program gives to [`keep`], such as the files that a window has open.
//!
//! Each of them is written by itself, one write after the other, and one that hangs holds up no other. A write that failed is tried again, and
//! the person hears of it when that doesn't help. The program ends when everything is stored, or when the person gives up what can't be.

use crate::dialogs::{self, Choice, NotAsked, Question};
use crate::ending::{self, Stores};
use crate::settings;
use futures::FutureExt;
use futures::future::Shared;
use gpui::text::t;
use gpui::{App, AppContext, AsyncApp, Global, Result, SharedString, Task};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Changes come in rows: a window that is dragged, a text that is typed.
const SOON: Duration = Duration::from_millis(300);
/// While they don't pause, this is the longest that one waits.
const LONGEST: Duration = Duration::from_secs(3);
/// After this time a write that failed is tried again.
const AGAIN: Duration = Duration::from_secs(30);

/// Puts a state on the disk. It runs beside the windows, and has with it all that it needs. It writes the file whole or not at all: the
/// program can go in the middle.
pub type Write = Box<dyn FnOnce() -> Result<()> + Send>;

/// Copies the state as it is now. `None`: what it read is gone.
type Read = Rc<dyn Fn(&mut App) -> Option<Write>>;

/// Ends with the write, and with the reason when it failed.
type Ends = Shared<Task<Result<(), SharedString>>>;

/// Something that is kept, until [`Kept::stop`] or the end of the program.
#[derive(Clone)]
pub struct Kept(u64);

struct Keeper {
    /// For the log and the end.
    name: SharedString,
    /// For the person.
    what: SharedString,
    read: Read,
    /// The write that hasn't begun. A newer one takes its place, so a slow disk never has more than one to do. None when the last one begins: it
    /// was called off.
    waits: Arc<Mutex<Option<Write>>>,
    last: Option<Ends>,
    /// Since when a change waits, and what stores it.
    soon: Option<(Instant, Task<()>)>,
    /// Looks how the last write ended.
    after: Option<Task<()>>,
    trouble: Option<Trouble>,
}

/// Something couldn't be stored.
struct Trouble {
    since: Instant,
    why: SharedString,
    /// The person knows.
    told: bool,
}

#[derive(Default)]
struct Keeping {
    next: u64,
    all: BTreeMap<u64, Keeper>,
    /// The person is being told.
    tells: bool,
}

impl Global for Keeping {}

/// Keeps a state on the disk from now on. `read` copies it as it is now, on the thread of the windows: it waits for nothing and asks no other
/// process. What it gives back writes the copy, in the background. With `None` the state is gone, and nothing is written.
///
/// `name` stands in the log, and in the question to the person when it can't be stored: "the files of this window". It names no file of the
/// person's. Each has one of its own; a second one with the same name gets a number.
pub fn keep(name: impl Into<SharedString>, read: impl Fn(&mut App) -> Option<Write> + 'static, cx: &mut App) -> Kept {
    let name = free(name.into(), cx);
    keep_as(name.clone(), name, read, cx)
}

/// The end tells them apart by their names, and so does the person.
fn free(name: SharedString, cx: &mut App) -> SharedString {
    let keeping = cx.default_global::<Keeping>();
    if name == settings::STORES || keeping.all.values().any(|known| known.name == name) {
        format!("{name} ({})", keeping.next + 1).into()
    } else {
        name
    }
}

/// As [`keep`], with words of their own for the person.
pub(crate) fn keep_as(
    name: impl Into<SharedString>,
    what: SharedString,
    read: impl Fn(&mut App) -> Option<Write> + 'static,
    cx: &mut App,
) -> Kept {
    ending::watch(cx);
    let name = free(name.into(), cx);
    let keeping = cx.default_global::<Keeping>();
    keeping.next += 1;
    let id = keeping.next;
    let keeper = Keeper {
        name,
        what,
        read: Rc::new(read),
        waits: Arc::default(),
        last: None,
        soon: None,
        after: None,
        trouble: None,
    };
    keeping.all.insert(id, keeper);
    Kept(id)
}

impl Kept {
    /// It has changed. It is stored when the changes pause, and now and then while they don't.
    pub fn changed(&self, cx: &mut App) {
        let now = cx.background_executor().now();
        let Some(since) = self.keeper(cx).map(|k| k.soon.as_ref().map_or(now, |(since, _)| *since)) else {
            return;
        };
        let wait = SOON.min(LONGEST.saturating_sub(now - since));
        let kept = self.clone();
        let soon = cx.spawn(async move |cx| {
            cx.background_executor().timer(wait).await;
            cx.update(|cx| drop(kept.now(cx)));
        });
        if let Some(keeper) = self.keeper(cx) {
            keeper.soon = Some((since, soon));
        }
    }

    /// Ends when the state as it is now is on the disk, or with the reason why it isn't. When the disk doesn't answer, it doesn't end. It may be
    /// called from the view whose state it is. When the task is dropped, nobody has promised that anything was written.
    pub fn stored(&self, cx: &mut App) -> Task<Result<()>> {
        let kept = self.clone();
        cx.spawn(async move |cx| {
            let ends = cx.update(|cx| kept.now(cx));
            let ends = ends.ok_or_else(|| anyhow::anyhow!("nothing is kept here any more"))?;
            ends.await.map_err(|why| anyhow::anyhow!("{why}"))
        })
    }

    /// Writes nothing more, and ends when the write that runs has ended. Then its file can go. One that has not begun never does.
    pub fn stop(&self, cx: &mut App) -> Task<()> {
        let keeper = cx.default_global::<Keeping>().all.remove(&self.0);
        let last = keeper.and_then(|keeper| {
            drop(waiting(&keeper.waits).take());
            keeper.last
        });
        cx.spawn(async move |_| {
            if let Some(last) = last {
                // conformance: dropped-error — the log has it, and the file is to go
                drop(last.await);
            }
        })
    }

    fn keeper<'a>(&self, cx: &'a mut App) -> Option<&'a mut Keeper> {
        cx.default_global::<Keeping>().all.get_mut(&self.0)
    }

    /// Writes the state as it is now. `None`: it is gone.
    fn now(&self, cx: &mut App) -> Option<Ends> {
        let keeper = self.keeper(cx)?;
        keeper.soon = None;
        let read = keeper.read.clone();
        let write = read(cx)?;
        self.write(write, cx)
    }

    /// As [`Self::now`], for the end: it waits also for the last write of a state that is gone.
    pub(crate) fn settled(&self, cx: &mut App) -> Option<Stores> {
        let now = self.now(cx);
        let keeper = self.keeper(cx)?;
        let (name, ends) = (keeper.name.clone(), now.or_else(|| keeper.last.clone())?);
        Some(Stores::new(name, ends.map(drop), cx))
    }

    /// Writes this after the write that runs, in the place of one that hasn't begun.
    pub(crate) fn write(&self, write: Write, cx: &mut App) -> Option<Ends> {
        let keeper = self.keeper(cx)?;
        if waiting(&keeper.waits).replace(write).is_some() {
            return keeper.last.clone();
        }
        let (name, waits, before) = (keeper.name.clone(), keeper.waits.clone(), keeper.last.clone());
        let stuck = ending::is_stuck(&name, cx);
        let last = cx.background_spawn(async move {
            if stuck {
                std::future::pending::<()>().await;
            }
            let before = match before {
                Some(before) => before.await.err(),
                None => None,
            };
            let Some(write) = waiting(&waits).take() else {
                return Err("it was called off".into());
            };
            write().map_err(|e| {
                let why = SharedString::from(e.to_string());
                if before.as_ref() != Some(&why) {
                    log::error!("{name} isn't stored: {e:#}");
                }
                why
            })
        });
        let last = last.shared();
        let (kept, ended) = (self.clone(), last.clone());
        let after = cx.spawn(async move |cx| {
            let why = ended.await.err();
            if let Some(wait) = cx.update(|cx| kept.look(why, cx)) {
                cx.background_executor().timer(wait).await;
                cx.update(|cx| drop(kept.now(cx)));
            }
        });
        let keeper = self.keeper(cx)?;
        keeper.last = Some(last.clone());
        keeper.after = Some(after);
        Some(last)
    }

    /// Looks how the last write ended. One that failed is tried again, and when that fails too the person learns of it, once. What else can't be
    /// stored just now is said with it.
    fn look(&self, why: Option<SharedString>, cx: &mut App) -> Option<Duration> {
        let now = cx.background_executor().now();
        let tells = cx.default_global::<Keeping>().tells;
        let keeper = self.keeper(cx)?;
        let Some(why) = why else {
            keeper.trouble = None;
            return None;
        };
        let trouble = keeper.trouble.get_or_insert_with(|| Trouble {
            since: now,
            why: why.clone(),
            told: false,
        });
        trouble.why = why;
        if !trouble.told && !tells && now - trouble.since >= AGAIN {
            tell(cx);
        }
        Some(AGAIN)
    }
}

fn waiting(waits: &Mutex<Option<Write>>) -> std::sync::MutexGuard<'_, Option<Write>> {
    waits.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Says what isn't stored. Without a window it is said at a later try.
fn tell(cx: &mut App) {
    let keeping = cx.default_global::<Keeping>();
    let (mut ids, mut all) = (vec![], vec![]);
    for (id, keeper) in &mut keeping.all {
        if let Some(trouble) = &mut keeper.trouble {
            trouble.told = true;
            ids.push(*id);
            all.push((keeper.what.clone(), Some(trouble.why.clone())));
        }
    }
    let message = named(&all, t("keeping-unsaved"), t("keeping-unsaved-several"));
    let Some(asked) = ask(t("keeping-unsaved-title"), message, vec![again()], cx) else {
        return untold(&ids, cx);
    };
    cx.default_global::<Keeping>().tells = true;
    cx.spawn(async move |cx| {
        let answer = asked.await;
        cx.update(|cx| {
            cx.default_global::<Keeping>().tells = false;
            match answer {
                Ok(Some(_)) => ids.iter().for_each(|id| drop(Kept(*id).now(cx))),
                Ok(None) => {}
                // conformance: dropped-error — the window waits for another dialog, or has closed; it is asked again
                Err(_) => untold(&ids, cx),
            }
        });
    })
    .detach();
}

/// The person hasn't heard of these after all.
fn untold(ids: &[u64], cx: &mut App) {
    for id in ids {
        if let Some(trouble) = Kept(*id).keeper(cx).and_then(|keeper| keeper.trouble.as_mut()) {
            trouble.told = false;
        }
    }
}

/// Stores everything as it is now.
pub(crate) fn settled(cx: &mut App) -> Vec<Stores> {
    let all: Vec<_> = cx.default_global::<Keeping>().all.keys().map(|id| Kept(*id)).collect();
    all.into_iter().filter_map(|kept| kept.settled(cx)).collect()
}

/// What isn't stored, once the end has waited for [`settled`]: these were `late`, and the others failed.
fn unsaved(late: &[SharedString], cx: &mut App) -> Option<SharedString> {
    let mut all = vec![];
    if late.iter().any(|name| name == settings::STORES) {
        all.push((t("keeping-settings"), None));
    }
    for keeper in cx.default_global::<Keeping>().all.values() {
        let failed = || keeper.last.clone()?.now_or_never()?.err();
        if late.contains(&keeper.name) {
            all.push((keeper.what.clone(), None));
        } else if let Some(why) = failed() {
            all.push((keeper.what.clone(), Some(why)));
        }
    }
    let usual = |what: &SharedString| *what == t("keeping-settings") || *what == t("layout-what");
    match &all[..] {
        [] => None,
        all if all.iter().all(|(what, why)| why.is_none() && usual(what)) => Some(t("keeping-late")),
        all => Some(named(all, t("keeping-lost"), t("keeping-lost-several"))),
    }
}

/// The text for one of them, or for several, with what it is and why. Without a reason the disk doesn't answer.
fn named(all: &[(SharedString, Option<SharedString>)], one: SharedString, several: SharedString) -> SharedString {
    let why = |why: &Option<SharedString>| why.clone().unwrap_or_else(|| t("keeping-no-answer"));
    match all {
        [(what, reason)] => one.replace("{what}", what).replace("{why}", &why(reason)).into(),
        all => {
            let lines: Vec<_> = all.iter().map(|(what, reason)| format!("- {what}: {}", why(reason))).collect();
            several.replace("{list}", &lines.join("\n")).into()
        }
    }
}

/// Stores everything that is kept and what changed in the settings before the program ends. When that fails or doesn't end, the person decides;
/// false: the program stays. Somebody who wants to end without isn't asked again.
pub(crate) async fn may_end(cx: &mut AsyncApp) -> bool {
    loop {
        let all = cx.update(|cx| {
            let mut all = vec![settings::settled(cx)];
            all.extend(settled(cx));
            all
        });
        let late = ending::store(all, cx).await;
        let message = cx.update(|cx| unsaved(&late, cx).filter(|_| ending::may_ask(cx)));
        let Some(message) = message else { return true };
        let choices = vec![again(), Choice::new("quit", t("keeping-quit")).destroys()];
        let answer = match cx.update(|cx| ask(t("keeping-quit-title"), message, choices, cx)) {
            Some(asked) => asked.await,
            // Without a window there is nobody to ask, and an end that nobody sees refused would look like a fault. The time is used up, so the
            // steps after this one don't wait again.
            None => return true,
        };
        match answer {
            Ok(Some("again")) => cx.update(ending::again),
            Ok(Some(_)) => {
                cx.update(ending::give_up);
                return true;
            }
            Ok(None) => return false,
            // The window went just now, and another one may be there.
            Err(NotAsked::NoParent) => {}
            Err(NotAsked::Busy) => {
                log::warn!("the program doesn't end: something isn't stored, and a dialog that opens just now is in the way of asking");
                return false;
            }
            Err(e @ NotAsked::Window(_)) => {
                log::error!("the program ends without storing everything, and nobody could be asked: {e}");
                return true;
            }
        }
    }
}

fn again() -> Choice {
    Choice::new("again", t("keeping-again"))
}

fn ask(
    title: SharedString,
    message: SharedString,
    choices: Vec<Choice>,
    cx: &mut App,
) -> Option<Task<Result<Option<&'static str>, NotAsked>>> {
    let question = Question { title, message, choices };
    dialogs::ask_on_top(None, question, cx)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One has the sentence of the layout as it always was; of several each has its line.
    #[test]
    fn each_that_is_not_stored_is_named_with_its_reason() {
        let windows = || (t("layout-what"), Some("It is full.".into()));
        let files = || (SharedString::from("the files"), None);
        let text = |all: &[_]| named(all, t("keeping-lost"), t("keeping-lost-several")).to_string();
        assert_eq!(
            text(&[windows()]),
            "What you changed last in the windows and panels is lost then. It is full."
        );
        assert_eq!(
            text(&[windows(), files()]),
            "What you changed last is lost then:\n- the windows and panels: It is full.\n- the files: The disk does not answer."
        );
    }
}

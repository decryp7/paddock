//! Something that is asked for: the question, its newest answer, and whether one is on its way.

use super::changing::{Changes, Changing};
use super::live::{all, Again, Live};
use super::{job, standing, Answer, Asker, Counts, Of, Outcome};
use crate::app;
use crate::dto::{CommandError, ErrorCode};
use crate::pages::trouble::trouble;
use dyno_core::jobs::{JobOutput, JobSpec};
use dyno_core::protocol::{Reply, Request};
use dyno_core::read_at::{Newer, ReadAt, Wants};
use dyno_core::time::Timestamp;
use gpui::button::{Button, Kind};
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{
    div, px, AnyElement, App, AppContext, Context, Entity, EventEmitter, Global, IntoElement, ParentElement, SharedString, Styled, Task,
};
use paddock_desktop::jobs::{JobId, One};
use paddock_desktop::state::Trouble;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// A question to the agent. All that the answer depends on is in it, because the request is made of nothing else.
pub trait Question: Clone + PartialEq + 'static {
    /// What the agent answers.
    type Answer: Send + 'static;
    /// How long an answer counts as what is so now.
    const COUNTS: Counts;

    /// How it is asked for.
    fn how(&self) -> How<Self::Answer>;

    /// What was asked, for "This is the earlier result for ...": "A, both kinds, 100 MB".
    fn words(&self, region: &Region) -> String;

    /// From when the answer is.
    fn from(answer: &Self::Answer) -> From;

    /// The number that the agent gives to each state of it, where it has one. An answer with a lower one never takes the place of one with a
    /// higher one, because answers can overtake each other on their way.
    fn revision(_: &Self::Answer) -> Option<u64> {
        None
    }
}

/// How something is asked for.
pub enum How<T> {
    /// The agent answers at once.
    Ask(Request, fn(Reply) -> Option<T>),
    /// It takes a while: the job shows how far it is and can be cancelled.
    Job(JobSpec, fn(JobOutput) -> Option<T>),
}

/// From when an answer is.
pub enum From {
    /// The agent looked when it was asked.
    Asked,
    /// From an earlier time, and there is no newer one.
    Then(Timestamp),
    /// From an earlier time, and the agent is reading a newer one.
    ReadsAnother(Timestamp),
    /// From an earlier time, and a newer one could not be read, and why.
    NotAgain(Timestamp, String),
}

impl From {
    /// Of a value that the agent hands out with the time of its reading.
    pub fn of<T>(read: &ReadAt<T>) -> From {
        match read.newer() {
            Newer::None => From::Then(read.at()),
            Newer::IsRead => From::ReadsAnother(read.at()),
            Newer::Failed(why) => From::NotAgain(read.at(), why.clone()),
        }
    }
}

/// How often it is asked whether the newer one is there, and how long.
const LOOKS: Duration = Duration::from_secs(2);
/// The same for a job, which costs the agent more.
const LOOKS_BY_JOB: Duration = Duration::from_secs(10);
const LONGEST: Duration = Duration::from_secs(300);
const TOO_LONG: &str = "Dyno's agent has not finished the newer one in 5 minutes. Try again later.";

/// An answer came, or why there is none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Came;

/// The question that is chosen, and what is known of it. When another one is chosen, the earlier answer stays only under its own name.
pub struct Asked<Q: Question> {
    live: Live<Q::Answer>,
    chosen: Option<Q>,
    /// The question that the value answers.
    answered: Option<Q>,
    asker: Asker,
    /// The question that waits, or the time until the next one. Dropped, its answer is not taken.
    waits: Option<Task<()>>,
    job: Option<(JobId, Entity<One>)>,
    /// What waits is a job.
    is_job: bool,
    /// The person wants something else than the running job looks for. It begins when that one has ended, because the agent does one job of
    /// a kind at a time.
    another: bool,
    /// The person asked while nobody answered. It is asked again when somebody does.
    wished: bool,
    /// What the next question that begins is to bring.
    wants: Wants,
    /// What the question that waits was begun for.
    brings: Wants,
    /// Since when a newer one is waited for.
    since: Option<Instant>,
    changing: Changing,
}

impl<Q: Question> EventEmitter<Came> for Asked<Q> {}

impl<Q: Question> Changes for Asked<Q> {
    fn changing(&mut self) -> &mut Changing {
        &mut self.changing
    }

    /// As [`Asked::after_news`], without a word on the page: the control that waits says it.
    fn after_change(&mut self, cx: &mut Context<Self>) -> bool {
        if self.is_job {
            self.after_news(cx);
        } else if self.chosen.is_some() {
            (self.wants, self.since) = (Wants::Anew, None);
            self.live.asks_quietly();
            self.begins(cx);
            cx.notify();
        }
        self.chosen.is_some()
    }
}

impl<Q: Question> Asked<Q> {
    /// Nothing is asked yet.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        let mut live = Live::counting(Q::COUNTS);
        let again: Again = Rc::new(move |cx| {
            // conformance: dropped-error — whoever asked is gone
            let _ = this.update(cx, Self::again);
        });
        live.again = Some(again);
        Self {
            live,
            chosen: None,
            answered: None,
            asker: Asker::new(cx, Self::anew),
            waits: None,
            job: None,
            is_job: false,
            another: false,
            wished: false,
            wants: Wants::WhatIsKept,
            brings: Wants::WhatIsKept,
            since: None,
            changing: Changing::default(),
        }
    }

    /// The one of this program, made when somebody first wants it. It outlives its page: whoever comes back sees what is there.
    pub fn kept(cx: &mut App) -> Entity<Self> {
        struct Kept<Q: Question>(Entity<Asked<Q>>);
        impl<Q: Question> Global for Kept<Q> {}
        if let Some(kept) = cx.try_global::<Kept<Q>>() {
            return kept.0.clone();
        }
        let new = cx.new(Self::new);
        cx.set_global(Kept(new.clone()));
        new
    }

    /// Asks this when nobody has asked anything yet.
    pub fn first(&mut self, question: Q, cx: &mut Context<Self>) {
        if self.chosen.is_none() {
            self.ask(question, cx);
        }
    }

    /// This is the question from now on. The answer to an earlier one is not waited for, and an earlier job is cancelled.
    pub fn ask(&mut self, question: Q, cx: &mut Context<Self>) {
        self.asks_for(question, Wants::WhatIsKept, cx);
    }

    fn asks_for(&mut self, question: Q, wants: Wants, cx: &mut Context<Self>) {
        self.chosen = Some(question);
        self.wants = wants;
        self.since = None;
        self.wished = standing(cx).away().is_some();
        self.live.asks();
        if self.is_job {
            self.another = true;
            self.cancels(cx);
        } else {
            self.begins(cx);
        }
        self.names(cx);
        cx.notify();
    }

    /// Asks the same once more, because the person wants it. They get what is there now, not what the agent has kept.
    pub fn again(&mut self, cx: &mut Context<Self>) {
        let Some(chosen) = self.chosen.clone() else { return };
        // What is on its way brings it only when it was begun for that.
        if self.waits.is_none() || self.brings == Wants::WhatIsKept {
            self.asks_for(chosen, Wants::Anew, cx);
        } else {
            self.live.asks();
            cx.notify();
        }
    }

    /// The same without a word on the page, for a question that is asked every few seconds or when its page is opened again.
    pub fn again_quietly(&mut self, cx: &mut Context<Self>) {
        if self.waits.is_none() && self.chosen.is_some() {
            self.live.asks_quietly();
            self.begins(cx);
            cx.notify();
        }
    }

    /// Asks the same once more, because it is known to have changed. What is on its way may be from before that, so that one isn't waited for.
    pub fn after_news(&mut self, cx: &mut Context<Self>) {
        if let Some(chosen) = self.chosen.clone() {
            self.asks_for(chosen, Wants::Anew, cx);
        }
    }

    /// Whether the page shows what came of the person's last change of this, see [`Changing::is_at_rest`].
    pub fn is_at_rest(&self, name: &str) -> bool {
        self.changing.is_at_rest(name)
    }

    /// The question that is asked, or was last.
    pub fn chosen(&self) -> Option<&Q> {
        self.chosen.as_ref()
    }

    /// Whether an answer is on its way.
    pub fn is_asking(&self) -> bool {
        self.waits.is_some()
    }

    /// The value with its state, for [`all`].
    pub(super) fn live(&self) -> &Live<Q::Answer> {
        &self.live
    }

    /// The value, when it is of the agent that answers now; else why not, for the button that needs it.
    ///
    /// # Errors
    /// See [`Live::current`].
    pub fn current(&self, cx: &App) -> Result<&Q::Answer, SharedString> {
        let known = self.live.last_known().ok_or(());
        self.live.current(&standing(cx))?;
        known.map_err(|()| "It is not known yet.".into())
    }

    /// The last value, however old. Only for a model's decision, as [`Live::last_known`].
    pub fn last_known(&self) -> Option<&Q::Answer> {
        self.live.last_known()
    }

    /// The number of something in the answer, with the agent it is from, see [`Live::of`].
    pub fn of<I>(&self, id: impl FnOnce(&Q::Answer) -> Option<I>) -> Option<Of<I>> {
        self.live.of(id)
    }

    /// The person changed the value: `change` puts in what they got. `None`: that didn't work, or nothing is there to change.
    pub fn takes<U, R>(&mut self, outcome: Outcome<U>, change: impl FnOnce(&mut Q::Answer, U) -> R) -> Option<R> {
        self.live.takes(outcome, change)
    }

    /// The person changed the value, and the agent answered with the whole one as it is now.
    pub fn takes_whole(&mut self, outcome: Outcome<Q::Answer>) -> Option<()> {
        self.live.takes(outcome, Self::newest)
    }

    fn newest(kept: &mut Q::Answer, new: Q::Answer) {
        if Q::revision(&new) >= Q::revision(kept) {
            *kept = new;
        }
    }

    fn begins(&mut self, cx: &mut Context<Self>) {
        let Some(chosen) = &self.chosen else { return };
        #[cfg(test)]
        heard::<Q>(true, cx);
        self.is_job = false;
        self.brings = std::mem::take(&mut self.wants);
        let brings = self.brings;
        self.waits = Some(match chosen.how() {
            How::Ask(request, read) => {
                let answer = self.asker.ask_as(request, brings, read, cx);
                #[cfg(test)]
                let held = held::<Q>(cx);
                cx.spawn(async move |this, cx| {
                    let answer = answer.await;
                    #[cfg(test)]
                    if let Some(held) = held {
                        // Dropped is let go, too.
                        let _ = held.await;
                    }
                    // conformance: dropped-error — nobody waits for the answer any more
                    let _ = this.update(cx, |this, cx| this.ends(Ok(Some(answer)), cx));
                })
            }
            How::Job(spec, read) => {
                self.is_job = true;
                let told = if self.since.is_some() {
                    job::Told::WhenItFailed
                } else {
                    job::Told::HowItEnded
                };
                let begun = job::run_as(spec, brings, read, told, cx);
                cx.spawn(async move |this, cx| {
                    let answer = match begun.await {
                        Ok(begun) => {
                            // conformance: dropped-error — nobody looks at the job any more
                            let _ = this.update(cx, |this, cx| this.began(begun.id, cx));
                            Ok(begun.ends.await)
                        }
                        Err(e) => Err(e),
                    };
                    // conformance: dropped-error — nobody waits for the answer any more
                    let _ = this.update(cx, |this, cx| this.ends(answer, cx));
                })
            }
        });
    }

    fn began(&mut self, id: JobId, cx: &mut Context<Self>) {
        let jobs = app::jobs(cx);
        self.job = Some((id, cx.new(|cx| One::new(&jobs, id, cx))));
        if self.another {
            self.cancels(cx);
        }
        cx.notify();
    }

    fn cancels(&self, cx: &mut Context<Self>) {
        if let Some((id, _)) = self.job {
            app::jobs(cx).update(cx, |jobs, cx| jobs.cancel(id, cx));
        }
    }

    /// Another agent came, or news was lost. A job is begun only when the person wants it.
    fn anew(&mut self, cx: &mut Context<Self>) {
        let asks = |q: &Q| matches!(q.how(), How::Ask(..));
        if self.chosen.as_ref().is_some_and(|q| asks(q) || self.job.is_none()) {
            self.live.asks_quietly();
            self.begins(cx);
        } else if self.wished && self.waits.is_none() {
            self.wished = false;
            self.live.asks();
            self.begins(cx);
        }
        self.live.is_back();
        cx.notify();
    }

    /// Every question ends here. `Ok(None)`: somebody cancelled the job. An error: it did not begin.
    fn ends(&mut self, answer: Result<Option<Answer<Q::Answer>>, CommandError>, cx: &mut Context<Self>) {
        #[cfg(test)]
        heard::<Q>(false, cx);
        (self.job, self.waits, self.is_job) = (None, None, false);
        if std::mem::take(&mut self.another) {
            self.begins(cx);
            return cx.notify();
        }
        self.changing.was_read();
        // The person's wish outlives a question only when there was no agent to ask.
        let unheard = |e: &CommandError| e.code == ErrorCode::AgentUnavailable;
        let unheard = match &answer {
            Ok(answer) => answer.as_ref().and_then(Answer::problem).is_some_and(unheard),
            Err(e) => unheard(e),
        };
        let wished = std::mem::take(&mut self.wished) && unheard;
        if wished {
            self.wants = self.brings;
        }
        match answer {
            Ok(Some(answer)) => self.takes_answer(answer, cx),
            Ok(None) => {
                self.since = None;
                self.live.stopped();
            }
            Err(e) => {
                self.since = None;
                self.live.troubled(trouble(&e));
            }
        }
        if standing(cx).away().is_some() {
            self.wished = wished;
        } else {
            self.live.is_back();
            // The connection came while this was on its way to nobody.
            if wished {
                self.live.asks();
                self.begins(cx);
            }
        }
        self.names(cx);
        cx.emit(Came);
        cx.notify();
    }

    fn takes_answer(&mut self, answer: Answer<Q::Answer>, cx: &mut Context<Self>) {
        let from = answer.said().map(Q::from);
        let is_same = self.answered == self.chosen;
        if from.is_some() {
            self.answered.clone_from(&self.chosen);
        }
        match from {
            Some(From::Asked) if is_same => self.live.merges(answer, Self::newest),
            None | Some(From::Asked) => self.live.came(answer),
            Some(From::Then(at)) => self.live.came(answer.dated(at)),
            Some(From::ReadsAnother(at)) => {
                self.live.came(answer.dated(at));
                return self.looks_again(cx);
            }
            Some(From::NotAgain(at, why)) => {
                self.live.came(answer.dated(at));
                self.live.troubled(Trouble::Failed(why.into()));
            }
        }
        self.since = None;
    }

    /// The agent reads a newer one, and tells nobody when it is there.
    fn looks_again(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        if now.saturating_duration_since(*self.since.get_or_insert(now)) >= LONGEST {
            self.since = None;
            return self.live.troubled(Trouble::Failed(TOO_LONG.into()));
        }
        self.live.asks();
        self.brings = Wants::WhatIsKept;
        let is_job = self.chosen.as_ref().is_some_and(|q| matches!(q.how(), How::Job(..)));
        let pause = if is_job { LOOKS_BY_JOB } else { LOOKS };
        self.waits = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(pause).await;
            // conformance: dropped-error — nobody waits for the newer one any more
            let _ = this.update(cx, Self::begins);
        }));
    }

    /// Says beside a value that it answers an earlier question.
    fn names(&mut self, cx: &App) {
        let earlier = self.answered.as_ref().filter(|q| Some(*q) != self.chosen.as_ref());
        self.live.earlier = earlier.map(|q| SharedString::from(q.words(Region::get(cx))));
    }

    /// The job while there is one that the person asked for, and below it the value, or why there is none.
    pub fn draw<E: IntoElement>(&self, id: &'static str, draw: impl FnOnce(&Q::Answer) -> E, cx: &App) -> AnyElement {
        #[cfg(test)]
        if let Some(heard) = cx.try_global::<Heard>() {
            let name = std::any::type_name::<Q>();
            heard.drawn.borrow_mut().insert(name, (id, self.answered.is_some()));
        }
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h(px(0.0))
            .gap(Theme::get(cx).space.s3)
            .children(self.job.as_ref().filter(|_| self.since.is_none()).map(|(_, one)| one.clone()))
            .child(div().flex_1().min_h(px(0.0)).child(all(self).draw(id, draw, cx)))
            .into_any_element()
    }

    /// The button that asks the same once more.
    pub fn refresh(&self, id: &'static str) -> Button {
        let again = self.live.again.clone();
        Button::new(id, Kind::Ordinary, "Read again")
            .off(self.is_asking() || self.chosen.is_none())
            .on_click(move |_, _, cx| {
                if standing(cx).away().is_some() {
                    super::again(cx);
                }
                if let Some(again) = &again {
                    again(cx);
                }
            })
    }
}

/// The questions that were asked, for a test that looks at all pages. It is there only when the test puts it there.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct Heard {
    /// The names of their types, in the order in which they were asked.
    pub asked: Vec<&'static str>,
    /// Those that have no answer yet.
    pub waiting: Vec<&'static str>,
    /// How long the answer of each counts.
    pub counts: std::collections::BTreeMap<&'static str, Counts>,
    /// What a page has drawn of them: under which id, and whether an answer was there.
    pub drawn: std::cell::RefCell<std::collections::BTreeMap<&'static str, (&'static str, bool)>>,
}

#[cfg(test)]
impl Global for Heard {}

#[cfg(test)]
fn heard<Q: Question>(begins: bool, cx: &mut App) {
    if cx.has_global::<Heard>() {
        let (heard, name) = (cx.global_mut::<Heard>(), std::any::type_name::<Q>());
        heard.waiting.retain(|one| *one != name);
        if begins {
            heard.asked.push(name);
            heard.counts.insert(name, Q::COUNTS);
            heard.waiting.push(name);
        }
    }
}

/// The answers that a test holds back.
#[cfg(test)]
struct Held {
    question: &'static str,
    until: futures::future::Shared<futures::channel::oneshot::Receiver<()>>,
    asked: std::rc::Rc<std::cell::Cell<usize>>,
}

#[cfg(test)]
impl Global for Held {}

/// Dropped, it lets the answers go.
#[cfg(test)]
pub(crate) struct Hold {
    _lets_go: futures::channel::oneshot::Sender<()>,
    asked: std::rc::Rc<std::cell::Cell<usize>>,
}

#[cfg(test)]
impl Hold {
    /// How often the question was asked since.
    pub fn asked(&self) -> usize {
        self.asked.get()
    }
}

/// The answers to this question come only when what this gives is dropped. It can also be something that the agent sends at each change,
/// such as `Settings`. What the page shows only until an answer comes, such as a switch that is off, a test sees with this:
/// `let held = stage.cx.update(hold::<Settings>); page.click("notifications"); assert!(!page.is_on("notifications")); drop(held);`
#[cfg(test)]
pub(crate) fn hold<Q: 'static>(cx: &mut App) -> Hold {
    use futures::FutureExt;
    let (lets_go, until) = futures::channel::oneshot::channel();
    let asked = std::rc::Rc::default();
    cx.set_global(Held {
        question: std::any::type_name::<Q>(),
        until: until.shared(),
        asked: std::rc::Rc::clone(&asked),
    });
    Hold { _lets_go: lets_go, asked }
}

#[cfg(test)]
pub(crate) fn held<Q: 'static>(cx: &App) -> Option<futures::future::Shared<futures::channel::oneshot::Receiver<()>>> {
    let held = cx.try_global::<Held>()?;
    if held.question != std::any::type_name::<Q>() {
        return None;
    }
    held.asked.set(held.asked.get() + 1);
    Some(held.until.clone())
}

/// So that a test can put an answer where the engine has none.
#[cfg(test)]
impl<Q: Question> Asked<Q> {
    pub(crate) fn answer(&mut self, said: Result<Q::Answer, CommandError>, cx: &mut Context<Self>) {
        self.ends(Ok(Some(super::said(said, cx))), cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::Stage;
    use crate::data::{act, Shows};
    use crate::link::ports::Launcher;
    use crate::testrig::Tools;
    use dyno_core::extras::sleep::SleepReport;
    use dyno_core::process::ListOrReason;
    use gpui::test_support::Page;
    use gpui::{InteractiveElement, Render, TestAppContext, Window, WindowOptions};
    use paddock_desktop::windows;

    const BLOCKER: &str = "WHO UID USER PID COMM WHAT WHY MODE\nPlayer 1000 sam 2210 player sleep Playing audio block\n";

    /// How many alerts there are, at most so many.
    #[derive(Debug, Clone, PartialEq)]
    struct Alerts(u32);

    impl Question for Alerts {
        type Answer = usize;
        const COUNTS: Counts = Counts::Once;
        fn how(&self) -> How<usize> {
            let read = |reply| match reply {
                Reply::Alerts(all) => Some(all.len()),
                _ => None,
            };
            How::Ask(Request::Alerts { limit: self.0 }, read)
        }
        fn words(&self, _: &Region) -> String {
            format!("at most {}", self.0)
        }
        // More than a hundred stand for a list that the agent has only kept.
        fn from(answer: &usize) -> From {
            match answer {
                100.. => From::ReadsAnother(Timestamp(1000)),
                50.. => From::Then(Timestamp(1000)),
                _ => From::Asked,
            }
        }
    }

    /// What keeps the computer awake. The name makes two different questions of one job.
    #[derive(Debug, Clone, PartialEq)]
    struct Awake(&'static str);

    impl Question for Awake {
        type Answer = SleepReport;
        const COUNTS: Counts = Counts::Once;
        fn how(&self) -> How<SleepReport> {
            let read = |output| match output {
                JobOutput::Sleep(report) => Some(*report),
                _ => None,
            };
            How::Job(JobSpec::SleepBlockers, read)
        }
        fn words(&self, _: &Region) -> String {
            self.0.into()
        }
        // Nothing at all stands for a list that the agent has only kept.
        fn from(answer: &SleepReport) -> From {
            if answer.blockers.items().is_none() {
                From::ReadsAnother(Timestamp(1000))
            } else {
                From::Asked
            }
        }
    }

    fn named(name: String) -> impl IntoElement {
        div().debug_selector(move || name.clone()).child("value")
    }

    struct Probe(Entity<Asked<Alerts>>);

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let asked = self.0.read(cx);
            let draw = |n: &usize| named(format!("{n} alerts"));
            div()
                .size_full()
                .child(asked.refresh("read-again"))
                .child(asked.draw("alerts", draw, cx))
        }
    }

    fn shown(stage: &Stage) -> (Entity<Asked<Alerts>>, Page) {
        let asked = stage.cx.update(|cx| cx.new(Asked::<Alerts>::new));
        let of = asked.clone();
        drop(
            stage
                .cx
                .update(|cx| windows::show("probe", WindowOptions::default(), cx, |_, cx| cx.new(|_| Probe(of)))),
        );
        (asked, stage.window("probe"))
    }

    fn change<Q: Question, R>(stage: &Stage, of: &Entity<Asked<Q>>, f: impl FnOnce(&mut Asked<Q>, &mut Context<Asked<Q>>) -> R) -> R {
        stage.cx.update(|cx| of.update(cx, f))
    }

    fn state<Q: Question>(stage: &Stage, of: &Entity<Asked<Q>>) -> Shows<()> {
        stage.cx.read(|cx| all(of.read(cx)).shows(&standing(cx)).map(|_| ()))
    }

    /// A folder was searched, the person chooses another one, and that search has no answer.
    #[gpui::test]
    fn an_answer_stays_only_under_its_own_question(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let (asked, page) = shown(&stage);
        change(&stage, &asked, |a, cx| a.first(Alerts(5), cx));
        change(&stage, &asked, |a, cx| a.answer(Ok(3), cx));
        assert!(page.shows("3 alerts") && page.shows("alerts-time"));
        change(&stage, &asked, |a, cx| a.ask(Alerts(7), cx));
        let earlier = |shows: &Shows<()>| matches!(shows, Shows::Earlier(_, e) if &*e.about == "at most 5");
        assert!(earlier(&state(&stage, &asked)), "while the new one is on its way");
        change(&stage, &asked, |a, cx| a.answer(Err(CommandError::internal("No answer.")), cx));
        assert!(earlier(&state(&stage, &asked)));
        assert!(page.shows("3 alerts") && page.shows("alerts-reason"));
        change(&stage, &asked, |a, cx| a.answer(Ok(4), cx));
        assert!(matches!(state(&stage, &asked), Shows::Then(..)));
        // The first question again: nothing was asked, but the answer is not the one to it.
        change(&stage, &asked, |a, cx| a.ask(Alerts(5), cx));
        assert!(matches!(state(&stage, &asked), Shows::Earlier(_, e) if &*e.about == "at most 7"));
        page.vanish();
    }

    /// The time above an answer stays while it is read again, and says so. The bar of the kit comes only where no time stands.
    #[gpui::test]
    fn the_time_above_an_answer_says_that_it_is_read_again(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let (asked, page) = shown(&stage);
        change(&stage, &asked, |a, cx| a.first(Alerts(5), cx));
        change(&stage, &asked, |a, cx| a.answer(Ok(3), cx));
        let above = page.bounds("alerts-time");
        let place = page.bounds("3 alerts");
        assert!(above.is_some() && !page.shows("alerts-reads"));
        // The agent can't answer as long as somebody else has its readings.
        let shared = stage.agent.shared();
        let held = shared.core.lock().unwrap();
        page.click("read-again");
        assert!(page.shows("alerts-reads") && !page.shows("alerts-above"));
        let now = stage.meanwhile(&held, || (page.bounds("alerts-time"), page.bounds("3 alerts")));
        assert_eq!(now, (above, place), "nothing moves");
        drop(held);
        stage.until("it is read", || !page.shows("alerts-reads"));
        assert!(page.shows("alerts-time"));
        // A failure has its reason in the bar, also while it is tried again.
        change(&stage, &asked, |a, cx| a.answer(Err(CommandError::internal("No answer.")), cx));
        assert!(page.shows("alerts-reason") && !page.shows("alerts-reads"));
        let held = shared.core.lock().unwrap();
        page.click("alerts-again");
        assert!(page.shows("alerts-reason") && !page.shows("alerts-reads"));
        drop(held);
        stage.until("it is there again", || !page.shows("alerts-reason"));
        page.vanish();
    }

    /// The agent gives a kept list and reads the new one, or never gets there.
    #[gpui::test]
    fn an_answer_that_is_being_renewed_is_asked_for_again_until_an_end(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let asked = stage.cx.update(|cx| cx.new(Asked::<Alerts>::new));
        change(&stage, &asked, |a, cx| a.ask(Alerts(5), cx));
        change(&stage, &asked, |a, cx| a.answer(Ok(100), cx));
        assert!(matches!(state(&stage, &asked), Shows::Then((), at) if at.as_second() == 1));
        stage.later(LOOKS);
        stage.until(
            "it was asked again, and the agent has the new one",
            || matches!(state(&stage, &asked), Shows::Then((), at) if at.as_second() > 1),
        );
        // One from an earlier time that nobody renews.
        change(&stage, &asked, |a, cx| a.answer(Ok(50), cx));
        assert!(matches!(state(&stage, &asked), Shows::Then((), at) if at.as_second() == 1));
        assert!(!change(&stage, &asked, |a, _| a.is_asking()));
        // The agent goes on giving the kept list.
        change(&stage, &asked, |a, cx| a.answer(Ok(100), cx));
        change(&stage, &asked, |a, _| {
            a.since = a.since.map(|since| since.checked_sub(LONGEST).unwrap())
        });
        change(&stage, &asked, |a, cx| a.answer(Ok(100), cx));
        assert!(matches!(state(&stage, &asked), Shows::Old((), _, Trouble::Failed(why)) if why == TOO_LONG));
        assert!(!change(&stage, &asked, |a, _| a.is_asking()));
    }

    #[gpui::test]
    fn a_question_is_asked_again_by_the_person_and_for_another_agent(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let (asked, page) = shown(&stage);
        change(&stage, &asked, |a, cx| a.first(Alerts(5), cx));
        stage.until("it is answered", || matches!(state(&stage, &asked), Shows::Then(..)));
        change(&stage, &asked, |a, cx| a.first(Alerts(9), cx));
        assert_eq!(
            change(&stage, &asked, |a, _| a.chosen().cloned()),
            Some(Alerts(5)),
            "only the first time"
        );
        change(&stage, &asked, |a, cx| a.answer(Err(CommandError::internal("No answer.")), cx));
        assert!(page.shows("alerts-reason"));
        page.click("alerts-again");
        stage.until("the reason is gone", || matches!(state(&stage, &asked), Shows::Then(..)));
        change(&stage, &asked, |a, cx| a.answer(Ok(3), cx));
        page.click("read-again");
        stage.until("it is read again", || !page.shows("3 alerts"));
        change(&stage, &asked, |a, cx| a.answer(Ok(3), cx));
        stage.agent.finish(Duration::ZERO);
        stage.until("the new agent was asked", || {
            matches!(state(&stage, &asked), Shows::Then(..)) && !page.shows("3 alerts")
        });
        page.vanish();
    }

    /// Only after the person's own change, and whatever becomes of the question: a control that waits for it is never off for good.
    #[gpui::test]
    fn a_change_waits_until_its_question_ends(cx: &mut TestAppContext) {
        type End<'a> = &'a dyn Fn(&mut Asked<Alerts>, &mut Context<Asked<Alerts>>);
        let ends: [(&str, End); 4] = [
            ("answered", &|a, cx| a.answer(Ok(2), cx)),
            ("refused", &|a, cx| a.answer(Err(CommandError::internal("No answer.")), cx)),
            ("nobody answered in time", &|a, cx| {
                a.answer(Err(CommandError::new(ErrorCode::Timeout, "late")), cx)
            }),
            ("the agent is away", &|a, cx| a.answer(Err(CommandError::unavailable()), cx)),
        ];
        let stage = Stage::new(cx);
        stage.cx.update(|cx| cx.set_global(Heard::default()));
        let asked = || stage.cx.read(|cx| cx.global::<Heard>().asked.len());
        for (how, end) in ends {
            let of = stage.cx.update(|cx| cx.new(Asked::<Alerts>::new));
            let before = asked();
            let answered = |a: &mut Asked<Alerts>, change, cx: &mut Context<Asked<Alerts>>| {
                let is_read = a.after_change(cx);
                a.changing().is_answered(change, is_read);
            };
            change(&stage, &of, |a, cx| {
                let first = a.changing().is_sent(vec!["it".into()]);
                answered(a, first, cx);
                assert!(a.is_at_rest("it"), "nothing was asked yet, so nothing is read");
                a.ask(Alerts(5), cx);
                a.answer(Ok(1), cx);
                a.again_quietly(cx);
                assert!(a.is_at_rest("it"), "a reading that begins by itself turns nothing off");
                a.again(cx);
                let second = a.changing().is_sent(vec!["it".into()]);
                assert!(!a.is_at_rest("it") && a.is_at_rest("another"));
                answered(a, second, cx);
                assert!(!a.is_at_rest("it"));
                a.after_news(cx);
                assert!(!a.is_at_rest("it"), "the answer to the newer question is waited for");
                end(a, cx);
                assert!(a.is_at_rest("it"), "{how}");
            });
            assert_eq!(asked() - before, 5, "what is on its way may be from before the change");
        }
    }

    /// Only a person who reads again makes the agent read. Whoever comes to a page, and Dyno itself, get what is kept.
    #[gpui::test]
    fn what_the_agent_is_asked_to_bring_follows_from_who_asks(cx: &mut TestAppContext) {
        type Act = fn(&mut Asked<Alerts>, &mut Context<Asked<Alerts>>);
        let rows: [(&str, Act, Wants); 8] = [
            ("the page is opened", |a, cx| a.first(Alerts(5), cx), Wants::WhatIsKept),
            ("another one is chosen", |a, cx| a.ask(Alerts(5), cx), Wants::WhatIsKept),
            (
                "the page is opened again",
                |a, cx| {
                    a.ask(Alerts(5), cx);
                    a.answer(Ok(1), cx);
                    a.again_quietly(cx);
                },
                Wants::WhatIsKept,
            ),
            (
                "another agent came",
                |a, cx| {
                    a.ask(Alerts(5), cx);
                    a.answer(Ok(1), cx);
                    a.anew(cx);
                },
                Wants::WhatIsKept,
            ),
            (
                "the person reads again",
                |a, cx| {
                    a.ask(Alerts(5), cx);
                    a.answer(Ok(1), cx);
                    a.again(cx);
                },
                Wants::Anew,
            ),
            (
                "while what is kept is on its way",
                |a, cx| {
                    a.ask(Alerts(5), cx);
                    a.again(cx);
                },
                Wants::Anew,
            ),
            (
                "twice",
                |a, cx| {
                    a.ask(Alerts(5), cx);
                    a.again(cx);
                    a.again(cx);
                },
                Wants::Anew,
            ),
            (
                "and then chooses another one",
                |a, cx| {
                    a.ask(Alerts(5), cx);
                    a.again(cx);
                    a.ask(Alerts(7), cx);
                },
                Wants::WhatIsKept,
            ),
        ];
        let stage = Stage::new(cx);
        for (who, act, brings) in rows {
            let asked = stage.cx.update(|cx| cx.new(Asked::<Alerts>::new));
            assert_eq!(
                change(&stage, &asked, |a, cx| {
                    act(a, cx);
                    a.brings
                }),
                brings,
                "{who}"
            );
        }
    }

    /// The person reads again while nobody answers. The next agent reads for them, and doesn't give what it has kept.
    #[gpui::test]
    fn a_wish_to_read_again_outlives_the_connection(cx: &mut TestAppContext) {
        fn check<Q: Question>(stage: &Stage, question: Q) -> Entity<Asked<Q>> {
            let asked = stage.cx.update(|cx| cx.new(Asked::<Q>::new));
            change(stage, &asked, |a, cx| {
                a.chosen = Some(question);
                a.again(cx);
                a.answer(Err(CommandError::unavailable()), cx);
            });
            assert!(matches!(state(stage, &asked), Shows::Unknown(Trouble::Away(_))));
            asked
        }
        let stage = Stage::new(cx);
        stage.agent.tools("linux", Tools::new([("systemd-inhibit", BLOCKER)]));
        let hold = crate::data::tests::silence(&stage);
        stage.link().reconnect();
        stage.until("nobody answers", || stage.cx.read(|cx| standing(cx).away().is_some()));
        let (alerts, awake) = (check(&stage, Alerts(5)), check(&stage, Awake("A")));
        drop(hold);
        stage.until("both are read", || {
            matches!(state(&stage, &alerts), Shows::Then(..)) && matches!(state(&stage, &awake), Shows::Then(..))
        });
        assert_eq!(change(&stage, &alerts, |a, _| a.brings), Wants::Anew);
        assert_eq!(change(&stage, &awake, |a, _| a.brings), Wants::Anew);
    }

    /// The agent does one job of a kind at a time: a click on "Read again" ends the one that brings what is kept, a second click ends
    /// nothing.
    #[gpui::test]
    fn a_second_click_on_read_again_does_not_begin_the_job_again(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let (tools, goes_on) = Tools::held([("systemd-inhibit", BLOCKER)]);
        stage.agent.tools("linux", tools);
        let asked = stage.cx.update(|cx| cx.new(Asked::<Awake>::new));
        let gives_way = || change(&stage, &asked, |a, _| a.another);
        change(&stage, &asked, |a, cx| a.ask(Awake("A"), cx));
        change(&stage, &asked, |a, cx| a.again(cx));
        assert!(gives_way());
        drop(goes_on);
        stage.until("the reading for the person began", || !gives_way());
        change(&stage, &asked, |a, cx| a.again(cx));
        assert!(!gives_way());
        stage.until("it is read", || matches!(state(&stage, &asked), Shows::Then(..)));
    }

    /// The person chooses another folder while the first is searched, and then cancels.
    #[gpui::test]
    fn a_job_gives_way_to_the_newer_question_and_its_cancel_is_told(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let (tools, goes_on) = Tools::held([("systemd-inhibit", BLOCKER)]);
        stage.agent.tools("linux", tools.clone());
        let asked = stage.cx.update(Asked::<Awake>::kept);
        assert_eq!(asked, stage.cx.update(Asked::<Awake>::kept), "there is one");
        let runs = |asked: &Entity<Asked<Awake>>| change(&stage, asked, |a, _| a.job.as_ref().map(|(id, _)| *id));
        change(&stage, &asked, |a, cx| a.ask(Awake("A"), cx));
        stage.until("it runs", || runs(&asked).is_some() && tools.have_begun());
        let first = runs(&asked);
        change(&stage, &asked, |a, cx| a.ask(Awake("B"), cx));
        // The agent begins another one only when the first is cancelled. That is then the one that "B" gets.
        let (tools, second_goes_on) = Tools::held([("systemd-inhibit", BLOCKER)]);
        stage.agent.tools("linux", tools);
        let shared = stage.agent.shared();
        let begins = || JobId(shared.jobs.start(&shared, JobSpec::SleepBlockers).unwrap().id);
        stage.until("the first one is cancelled", || Some(begins()) != first);
        drop(goes_on);
        stage.until("the other one runs", || runs(&asked).is_some_and(|id| Some(id) != first));
        assert!(matches!(state(&stage, &asked), Shows::Waiting));
        let id = runs(&asked).unwrap().0;
        let heard = std::rc::Rc::new(std::cell::Cell::new(false));
        let cancels = stage
            .cx
            .read(|cx| act(Request::CancelJob { id }, |r| matches!(r, Reply::JobCancelled(_)).then_some(()), cx));
        let tells = heard.clone();
        let waits = async move |_: &mut gpui::AsyncApp| tells.set(cancels.await.problem().is_none());
        stage.cx.update(|cx| cx.spawn(waits).detach());
        stage.until("the agent has heard it", || heard.get());
        drop(second_goes_on);
        stage.until("the end is told", || matches!(state(&stage, &asked), Shows::Unknown(_)));
        assert!(!change(&stage, &asked, |a, _| a.is_asking()));
        change(&stage, &asked, |a, cx| a.again(cx));
        stage.until("it is read", || matches!(state(&stage, &asked), Shows::Then(..)));
    }

    /// The person clicks "Try again" while nobody answers. One click is enough.
    #[gpui::test]
    fn a_job_that_was_wanted_without_a_connection_begins_with_the_next_one(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        stage.agent.tools("linux", Tools::new([("systemd-inhibit", BLOCKER)]));
        let [wanted, left] = [(); 2].map(|()| stage.cx.update(|cx| cx.new(Asked::<Awake>::new)));
        let hold = crate::data::tests::silence(&stage);
        stage.link().reconnect();
        stage.until("nobody answers", || stage.cx.read(|cx| standing(cx).away().is_some()));
        change(&stage, &left, |a, _| a.chosen = Some(Awake("B")));
        change(&stage, &wanted, |a, cx| a.ask(Awake("A"), cx));
        for asked in [&wanted, &left] {
            change(&stage, asked, |a, cx| a.answer(Err(CommandError::unavailable()), cx));
            assert!(matches!(state(&stage, asked), Shows::Unknown(Trouble::Away(_))));
        }
        drop(hold);
        stage.until("it was read", || matches!(state(&stage, &wanted), Shows::Then(..)));
        let is_lost = |shows: &Shows<()>| matches!(shows, Shows::Unknown(Trouble::Failed(why)) if why.contains("went away"));
        assert!(
            is_lost(&state(&stage, &left)),
            "nobody wanted this one again, and the agent is there"
        );
    }

    /// What the person wanted while nobody answered has ended since. Another agent, hours later, is no reason to begin it again.
    #[gpui::test]
    fn a_wish_that_was_answered_or_cancelled_is_not_begun_again(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let late = || CommandError::new(ErrorCode::Timeout, "late");
        let report = || SleepReport {
            blockers: ListOrReason::capped(vec![dyno_core::extras::sleep::SleepBlocker {
                name: "film".into(),
                pid: None,
                prevents: dyno_core::extras::sleep::Prevents::Sleep,
                reason: String::new(),
                held_for: None,
            }]),
            ..SleepReport::at(Timestamp(1))
        };
        type End<'a> = &'a dyn Fn(&mut Asked<Awake>, &mut Context<Asked<Awake>>);
        let ends: [(&str, End); 3] = [
            ("answered", &|a, cx| a.answer(Ok(report()), cx)),
            ("cancelled", &|a, cx| a.ends(Ok(None), cx)),
            ("failed", &|a, cx| a.answer(Err(late()), cx)),
        ];
        let hold = crate::data::tests::silence(&stage);
        stage.link().reconnect();
        stage.until("nobody answers", || stage.cx.read(|cx| standing(cx).away().is_some()));
        for (how, end) in ends {
            let asked = stage.cx.update(|cx| cx.new(Asked::<Awake>::new));
            change(&stage, &asked, |a, cx| {
                a.ask(Awake("A"), cx);
                end(a, cx);
                a.anew(cx);
            });
            assert!(!change(&stage, &asked, |a, _| a.is_asking()), "{how}");
        }
        drop(hold);
        stage.until("somebody answers again", || stage.cx.read(|cx| standing(cx).away().is_none()));
    }

    /// The person sees the kept list and that a newer one is read. The jobs that look for it are none of their business.
    #[gpui::test]
    fn a_job_that_only_looks_for_a_newer_answer_has_no_card_and_no_message(cx: &mut TestAppContext) {
        struct Shown(Entity<Asked<Awake>>);
        impl Render for Shown {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let draw = |report: &SleepReport| named(format!("{} blockers", report.blockers.items().map_or(0, <[_]>::len)));
                div().size_full().child(self.0.read(cx).draw("awake", draw, cx))
            }
        }
        let stage = Stage::new(cx);
        let asked = stage.cx.update(|cx| cx.new(Asked::<Awake>::new));
        let of = asked.clone();
        let show = move |cx: &mut App| windows::show("shown", WindowOptions::default(), cx, |_, cx| cx.new(|_| Shown(of)));
        drop(stage.cx.update(show));
        let page = stage.window("shown");
        // No window is in front, so a job that is asked for is told.
        let is_told = || stage.main().shows("Reading sleep blockers: done");
        let card = |tools: &Tools| {
            let id = || change(&stage, &asked, |a, _| a.job.as_ref().map(|(id, _)| id.0));
            stage.until("the tool runs", || id().is_some() && tools.have_begun());
            page.shows(&format!("job-row-{}", id().unwrap()))
        };
        let holds = || {
            let (tools, goes_on) = Tools::held([("systemd-inhibit", BLOCKER)]);
            stage.agent.tools("linux", tools.clone());
            (tools, goes_on)
        };
        let (tools, goes_on) = holds();
        change(&stage, &asked, |a, cx| {
            a.chosen = Some(Awake("A"));
            a.answer(Ok(SleepReport::at(Timestamp(1))), cx);
        });
        assert!(matches!(state(&stage, &asked), Shows::Then(..)) && page.shows("awake-reads"));
        stage.later(LOOKS_BY_JOB);
        assert!(!card(&tools) && page.shows("0 blockers"));
        drop(goes_on);
        stage.until("the newer one is there", || page.shows("1 blockers"));
        assert!(!is_told());
        let (tools, goes_on) = holds();
        change(&stage, &asked, |a, cx| a.again(cx));
        assert!(card(&tools));
        drop(goes_on);
        stage.until("the person's own is told", is_told);
        stage.until("it is read", || !change(&stage, &asked, |a, _| a.is_asking()));
        page.vanish();
    }

    /// Two questions of one page: only the one that failed is asked again.
    #[gpui::test]
    fn try_again_asks_exactly_what_failed(cx: &mut TestAppContext) {
        struct Both(Entity<Asked<Alerts>>, Entity<Asked<Alerts>>);
        impl Render for Both {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let both = all((self.0.read(cx), self.1.read(cx)));
                div()
                    .size_full()
                    .child(both.draw("both", |(a, b)| named(format!("{a} and {b}")), cx))
            }
        }
        let stage = Stage::new(cx);
        let [a, b, c] = [(); 3].map(|()| stage.cx.update(|cx| cx.new(Asked::<Alerts>::new)));
        for (n, one) in [(5, &a), (7, &b)] {
            change(&stage, one, |one, cx| one.ask(Alerts(n), cx));
            change(&stage, one, |one, cx| one.answer(Ok(n as usize), cx));
        }
        let of = (a.clone(), b.clone());
        drop(
            stage
                .cx
                .update(|cx| windows::show("both", WindowOptions::default(), cx, |_, cx| cx.new(|_| Both(of.0, of.1)))),
        );
        let page = stage.window("both");
        change(&stage, &c, |c, cx| c.again(cx));
        assert!(!change(&stage, &c, |c, _| c.is_asking()) && matches!(state(&stage, &c), Shows::Unasked));
        let pair = |stage: &Stage| stage.cx.read(|cx| all((a.read(cx), c.read(cx))).shows(&standing(cx)).map(|_| ()));
        assert_eq!(
            pair(&stage),
            Shows::Unasked,
            "nobody has asked the third one, so it can't be tried again"
        );
        assert!(page.shows("5 and 7"));
        change(&stage, &b, |b, cx| b.answer(Err(CommandError::internal("No answer.")), cx));
        assert!(page.shows("5 and 7") && page.shows("both-reason"));
        let came = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        stage.cx.update(|cx| {
            for (name, one) in [("a", &a), ("b", &b)] {
                let to = came.clone();
                cx.subscribe(one, move |_, Came, _| to.borrow_mut().push(name)).detach();
            }
        });
        page.click("both-again");
        stage.until("the reason is gone", || !page.shows("both-reason"));
        stage.rests();
        assert_eq!(*came.borrow(), ["b"]);
        page.vanish();
    }
}

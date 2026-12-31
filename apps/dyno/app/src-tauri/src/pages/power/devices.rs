//! Waking other computers on the network, and whether this one can be woken.

use super::awake_model::capital;
use super::device_form;
use super::devices_model::{finding, heard, last_wake, nobody, of_device, of_neighbour, sent, tone};
use super::{off_in_settings, ticks, Does, Newer, Told};
use crate::app;
use crate::data::{self, job, Asked, Counts, From, How, Live, Question};
use crate::pages::parts::{badge, card, column, note, row, said, title, Tone};
use crate::pages::trouble;
use dyno_core::jobs::{JobOutput, JobSpec};
use dyno_core::metrics::Reading;
use dyno_core::power::Capability;
use dyno_core::protocol::{Reply, Request};
use dyno_core::wol::{Neighbour, Neighbours, ThisPcWol, WolDevice, WolOutcome, WolView};
use gpui::button::{Button, Kind};
use gpui::component::scroll::ScrollableElement;
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{
    div, px, AnyElement, AppContext, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, Styled, Subscription, Task, Window,
};
use paddock_desktop::dialogs::{self, Choice};
use paddock_desktop::jobs::One;
use paddock_desktop::state::Instead;
use std::time::Duration;

/// The computers that the system has talked to, without the saved ones.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Near;

impl Question for Near {
    type Answer = Neighbours;
    const COUNTS: Counts = Counts::Once;

    fn how(&self) -> How<Neighbours> {
        How::Ask(Request::WolCandidates, |reply| match reply {
            Reply::WolCandidates(near) => Some(near),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "the network".into()
    }

    fn from(_: &Neighbours) -> From {
        From::Asked
    }
}

/// What the system says about waking this computer.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ThisOne;

impl Question for ThisOne {
    type Answer = ThisPcWol;
    const COUNTS: Counts = Counts::Once;

    fn how(&self) -> How<ThisPcWol> {
        How::Ask(Request::WolReadiness, |reply| match reply {
            Reply::WolReadiness(ready) => Some(*ready),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "this computer".into()
    }

    fn from(_: &ThisPcWol) -> From {
        From::Asked
    }
}

/// A wake that the person began on this page. There is one for each computer.
struct Run {
    device: u64,
    name: String,
    test: bool,
    state: State,
}

enum State {
    Begins,
    Runs(Entity<One>),
    Ended(Box<Live<WolOutcome>>),
    Cancelled,
    Failed(String),
}

/// The tab.
pub(super) struct Devices {
    view: Entity<Told<WolView>>,
    near: Entity<Asked<Near>>,
    ready: Entity<Asked<ThisOne>>,
    runs: Vec<Run>,
    removes: Does,
    _ticks: Task<()>,
    _hears: [Subscription; 4],
}

impl Devices {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let view = Told::<WolView>::kept(cx);
        let (near, ready) = (Asked::<Near>::kept(cx), Asked::<ThisOne>::kept(cx));
        ready.update(cx, |ready, cx| match ready.chosen() {
            Some(_) => ready.again_quietly(cx),
            None => ready.ask(ThisOne, cx),
        });
        Self {
            _ticks: ticks(Duration::from_secs(30), cx),
            _hears: [
                cx.observe(&view, |_, _, cx| cx.notify()),
                cx.observe(&near, |_, _, cx| cx.notify()),
                cx.observe(&ready, |_, _, cx| cx.notify()),
                // A computer that was just saved is no longer one that can be added.
                cx.subscribe(&view, |tab: &mut Self, _, _: &Newer, cx| {
                    tab.near.update(cx, |near, cx| near.again_quietly(cx));
                }),
            ],
            view,
            near,
            ready,
            runs: Vec::new(),
            removes: Does::default(),
        }
    }

    fn wakes(&mut self, device: &WolDevice, test: bool, cx: &mut Context<Self>) {
        let id = device.id;
        self.begins(device, test);
        let read = |output| match output {
            JobOutput::Wol(outcome) => Some(*outcome),
            _ => None,
        };
        let begun = job::run(JobSpec::WolWake { id, test }, read, job::Told::HowItEnded, cx);
        cx.spawn(async move |tab, cx| {
            let state = match begun.await {
                Err(e) => State::Failed(trouble::said(&e)),
                Ok(begun) => {
                    // conformance: dropped-error — the person left the page, and a message says how it ended
                    let _ = tab.update(cx, |tab, cx| {
                        let jobs = app::jobs(cx);
                        let one = cx.new(|cx| One::new(&jobs, begun.id, cx));
                        tab.is(id, State::Runs(one), cx);
                    });
                    match begun.ends.await {
                        None => State::Cancelled,
                        Some(answer) => {
                            let mut brought = Live::counting(Counts::Once);
                            brought.came(answer);
                            State::Ended(Box::new(brought))
                        }
                    }
                }
            };
            // conformance: dropped-error — as above
            let _ = tab.update(cx, |tab, cx| tab.is(id, state, cx));
        })
        .detach();
        cx.notify();
    }

    fn is(&mut self, device: u64, state: State, cx: &mut Context<Self>) {
        if let Some(run) = self.runs.iter_mut().find(|run| run.device == device) {
            run.state = state;
            cx.notify();
        }
    }

    fn removes(device: &WolDevice, window: &Window, cx: &mut Context<Self>) {
        let question = dialogs::Question {
            title: format!("Remove \"{}\"?", device.name).into(),
            message: "Dyno forgets its address and its password. The computer itself doesn't change.".into(),
            choices: vec![Choice::new("remove", "Remove computer").destroys()],
        };
        let remove = Request::WolRemove { id: device.id };
        Does::once_sure(question, remove, |tab: &mut Self| &mut tab.removes, window, cx);
    }

    fn begins(&mut self, device: &WolDevice, test: bool) {
        self.runs.retain(|run| run.device != device.id);
        self.runs.push(Run {
            device: device.id,
            name: device.name.clone(),
            test,
            state: State::Begins,
        });
    }

    /// As between the click and the first word of the agent.
    #[cfg(test)]
    pub fn waits_for(&mut self, device: &WolDevice, cx: &mut Context<Self>) {
        self.begins(device, false);
        cx.notify();
    }

    fn device(&self, device: &WolDevice, off: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = Theme::get(cx);
        let id = device.id as usize;
        let quiet = |words: String| said(t.text.label, words).text_color(t.colors.text_muted);
        let button = |name: &'static str, kind, label: &str| Button::new((name, id), kind, format!("{label} {}", device.name));
        let run = self.runs.iter().find(|run| run.device == device.id);
        let busy = run.is_some_and(|run| matches!(run.state, State::Begins | State::Runs(_)));
        let wake = |name, kind, label, test| {
            let device = device.clone();
            button(name, kind, label)
                .off(off || busy)
                .on_click(cx.listener(move |tab, _, _, cx| tab.wakes(&device, test, cx)))
        };
        let (changes, removes) = (device.clone(), device.clone());
        let address = device.last_ip.as_deref().unwrap_or("no network address yet");
        let words = column(px(2.0))
            .child(
                row(t.space.s2)
                    .child(said(t.text.body, device.name.clone()).font_weight(FontWeight::MEDIUM))
                    .children(device.secure_on.then(|| badge("SecureOn", Tone::Info, cx))),
            )
            .child(quiet(format!("{}, {address}", device.mac)))
            .child(quiet(last_wake(device, data::standing(cx).time())));
        let buttons = row(t.space.s1)
            .flex_wrap()
            .child(wake("wake", Kind::Ordinary, "Wake", false))
            .child(wake("test-wake", Kind::Quiet, "Test", true))
            .child(
                button("change-device", Kind::Quiet, "Change")
                    .on_click(move |_, window, cx| device_form::show(of_device(&changes), changes.secure_on, window, cx)),
            )
            .child(
                button("remove-device", Kind::Quiet, "Remove")
                    .off(busy || self.removes.now)
                    .on_click(cx.listener(move |_, _, window, cx| Self::removes(&removes, window, cx))),
            );
        column(t.space.s2)
            // What was brought is drawn under one name for each computer.
            .id(("device", id))
            .child(words)
            .child(buttons)
            .children(run.map(|run| Self::run(run, cx)))
    }

    fn run(run: &Run, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let what = format!("{} {}", if run.test { "Testing" } else { "Waking" }, run.name);
        match &run.state {
            State::Begins => note("run", Tone::Info, format!("{what}: starting"), cx).into_any_element(),
            State::Runs(one) => one.clone().into_any_element(),
            State::Ended(brought) => {
                let draw = |outcome: &WolOutcome| {
                    let sent = outcome.sent.iter().map(sent);
                    column(t.space.s1)
                        .child(note("run", tone(outcome), outcome.message.clone(), cx))
                        .children(sent.map(|words| said(t.text.label, words).text_color(t.colors.text_muted)))
                };
                brought.draw("wake-result", draw, cx)
            }
            State::Cancelled => note("run", Tone::Info, format!("{what}: cancelled"), cx).into_any_element(),
            State::Failed(why) => note("run", Tone::Danger, why.clone(), cx).into_any_element(),
        }
    }

    fn computers(&self, view: &WolView, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let cannot = match &view.can_send {
            Capability::Known => None,
            Capability::CantTell { reason } => Some(format!(
                "Dyno cannot send a wake from here. {} Connect this computer to your network.",
                capital(reason)
            )),
        };
        let off = cannot.is_some();
        let list = if view.devices.is_empty() {
            let words = "Add one that Dyno sees on your network, or write its hardware address. Nothing is saved until you choose it.";
            Instead::nothing("no-devices", "No computers to wake yet", words).into_any_element()
        } else {
            let devices = view.devices.iter().map(|device| self.device(device, off, cx));
            column(t.space.s4).children(devices).into_any_element()
        };
        let add = Button::new("add-device", Kind::Ordinary, "Add by hand")
            .on_click(|_, window, cx| device_form::show(nobody(), false, window, cx));
        card(cx)
            .child(title("Your computers", cx))
            .children(cannot.map(|why| note("cannot-send", Tone::Warning, why, cx)))
            .children(self.removes.problem.clone().map(|why| note("problem", Tone::Danger, why, cx)))
            .child(list)
            .child(row(px(0.0)).child(add))
    }

    fn network(&self, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let near = self.near.read(cx);
        let looks = Button::new("look-near", Kind::Ordinary, "Look for computers")
            .off(near.is_asking())
            .on_click(cx.listener(|tab, _, _, cx| tab.near.update(cx, |near, cx| near.ask(Near, cx))));
        let words = "Computers that your system has talked to lately. One that is asleep may be missing: add it by hand then.";
        let drawn = near.chosen().map(|_| near.draw("near", |near| Self::found(near, cx), cx));
        card(cx)
            .child(title("On your network", cx))
            .child(said(t.text.body, words).text_color(t.colors.text_muted))
            .children(drawn)
            .child(row(px(0.0)).child(looks))
    }

    fn found(near: &Neighbours, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let missing = near.left_out.clone().map(|why| note("near-left-out", Tone::Warning, why, cx));
        if near.entries.is_empty() && missing.is_none() {
            let words = "Turn the other computer on and look again, or add it by hand.";
            return Instead::nothing("nobody-near", "No other computers seen", words).into_any_element();
        }
        let one = |near: &Neighbour| {
            let name = match &near.name {
                Reading::Available(name) => name.clone().unwrap_or_else(|| "The network knows no name".into()),
                Reading::Unavailable(why) => format!("Name not known: {why}"),
            };
            let about = format!("{}, {}, {}, {}", near.mac, near.ip, near.interface, heard(near.state));
            let input = of_neighbour(near);
            let words = column(px(0.0))
                .flex_1()
                .min_w(px(0.0))
                .child(said(t.text.body, name))
                .child(said(t.text.label, about).text_color(t.colors.text_muted));
            let id = SharedString::from(format!("add-near-{}-{}", near.mac, near.ip));
            let label = format!("Add {}", near.name.value().and_then(Option::as_ref).unwrap_or(&near.ip));
            let add =
                Button::new(id, Kind::Ordinary, label).on_click(move |_, window, cx| device_form::show(input.clone(), false, window, cx));
            row(t.space.s3).child(words).child(add)
        };
        column(t.space.s2)
            .children(missing)
            .children(near.entries.iter().map(one))
            .into_any_element()
    }

    fn this_one(&self, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let ready = self.ready.read(cx);
        let quiet = |words: String| said(t.text.body, words).text_color(t.colors.text_muted);
        let draw = |ready: &ThisPcWol| {
            if ready.items.is_empty() {
                let words = "The system gave no setting for it.";
                return Instead::nothing("nothing-found", "Nothing is known about waking this computer", words).into_any_element();
            }
            let items = ready.items.iter().map(finding).map(|f| {
                let name = said(t.text.body, f.title).font_weight(FontWeight::MEDIUM);
                column(px(0.0))
                    .child(row(t.space.s2).child(name).child(badge(f.verdict, f.tone, cx)))
                    .child(quiet(f.about))
                    .children(f.fix.map(|fix| said(t.text.body, fix)))
            });
            column(t.space.s3).children(items).into_any_element()
        };
        card(cx)
            .child(title("This computer", cx))
            .child(quiet("What Dyno can read about waking this computer from another one.".into()))
            .child(ready.draw("this-computer", draw, cx))
            .child(row(px(0.0)).child(ready.refresh("read-ready")))
    }

    fn both(&self, view: &WolView, cx: &Context<Self>) -> AnyElement {
        let inside = column(Theme::get(cx).space.s3).max_w(px(760.0));
        let inside = if view.enabled {
            inside.child(self.computers(view, cx)).child(self.network(cx))
        } else {
            let words = "Waking other computers is turned off in Dyno's settings. Your saved computers stay.";
            inside.child(off_in_settings(words, "wake", cx))
        };
        div()
            .size_full()
            .overflow_y_scrollbar()
            .child(inside.child(self.this_one(cx)))
            .into_any_element()
    }
}

impl Render for Devices {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let drawn = self.view.read(cx).live.draw("devices", |view| self.both(view, cx), cx);
        div().size_full().flex().flex_col().child(drawn)
    }
}

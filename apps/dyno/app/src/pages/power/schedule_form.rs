//! The form of a scheduled wake, in a window of its own.

use super::schedule_model::{at, chosen, device, repeat, stays, DAYS, JOB, REPEATS, WORKDAYS};
use super::{last_sent, switch, Does, Told};
use crate::data;
use crate::pages::clock::{self, clock};
use crate::pages::parts::{column, note, row, said, Tone};
use dyno_core::power::schedule::{validate, DynoJob, WakeField, WakeInput, WakeSchedule, WakesView};
use dyno_core::protocol::{Reply, Request};
use dyno_core::refused::Refused;
use dyno_core::wol::WolView;
use gpui::button::{Button, Kind};
use gpui::component::input::{InputEvent, InputState};
use gpui::field::{Choice, Entry, Field};
use gpui::theme::Theme;
use gpui::{
    App, AppContext, Context, Div, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, Styled, Subscription, Window,
};
use paddock_desktop::dialogs::{self, Confirm, OwnButtons};

/// Opens it over `window`.
pub(super) fn show(input: WakeInput, window: &Window, cx: &mut App) {
    let title = if input.id.is_some() {
        "Change a schedule"
    } else {
        "Add a schedule"
    };
    let closed = dialogs::own(window.window_handle(), title, cx, move |window, cx| {
        cx.new(|cx| Form::new(input, window, cx))
    });
    cx.spawn(async move |_| {
        if let Err(e) = closed.await {
            log::warn!("the form of a scheduled wake could not be shown: {e}");
        }
    })
    .detach();
}

struct Form {
    /// What is chosen. What is typed stands in the fields.
    input: WakeInput,
    name: Entity<InputState>,
    at: Entity<InputState>,
    stays: Entity<InputState>,
    repeat: Entity<Choice>,
    /// The chosen days; bit 0 is Monday.
    days: u8,
    wakes: Entity<Told<WakesView>>,
    saved: Entity<Told<WolView>>,
    /// What is wrong, once the person wanted to save.
    wrong: Option<Refused<WakeField>>,
    saves: Does,
    _hears: [Subscription; 5],
}

impl Form {
    fn new(input: WakeInput, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut line = |text: String, like: &'static str| cx.new(|cx| InputState::new(window, cx).default_value(text).placeholder(like));
        let name = line(input.name.clone(), "");
        let at = line(clock(input.minute_of_day), "07:00");
        let stays = line(input.stay_awake_minutes.map(|m| m.to_string()).unwrap_or_default(), "");
        let (now, days) = chosen(input.repeat);
        let entries = REPEATS.map(|(value, label)| Entry {
            value: value.into(),
            label: label.into(),
        });
        let repeat = cx.new(|cx| Choice::new(entries.into(), now, cx));
        let saved = Told::<WolView>::kept(cx);
        let typed = |field: &Entity<InputState>, cx: &mut Context<Self>| {
            cx.subscribe(field, |form: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    form.changed(cx);
                }
            })
        };
        Self {
            _hears: [
                typed(&name, cx),
                typed(&at, cx),
                typed(&stays, cx),
                cx.observe(&repeat, |form, _, cx| form.changed(cx)),
                cx.observe(&saved, |_, _, cx| cx.notify()),
            ],
            input,
            name,
            at,
            stays,
            repeat,
            days,
            wakes: Told::kept(cx),
            saved,
            wrong: None,
            saves: Does::default(),
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.wrong = None;
        cx.notify();
    }

    fn wanted(&self, cx: &App) -> WakeInput {
        WakeInput {
            name: self.name.read(cx).value().trim().to_owned(),
            minute_of_day: at(&self.at.read(cx).value()),
            stay_awake_minutes: stays(&self.stays.read(cx).value()),
            repeat: repeat(self.repeat.read(cx).chosen(), self.days),
            ..self.input.clone()
        }
    }

    /// The window stays open until it is saved, so that nothing typed is lost.
    fn saves(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.wanted(cx);
        // The agent's own rule, so that the words stand at their field.
        // at once: the check, and the agent looks again
        let (wakes, saved) = (last_sent(&self.wakes.read(cx).live), last_sent(&self.saved.read(cx).live));
        if let (Some(wakes), Some(saved)) = (wakes, saved) {
            let there: Vec<WakeSchedule> = wakes.rows.iter().map(|row| row.entry.clone()).collect();
            let devices: Vec<u64> = saved.devices.iter().map(|device| device.id).collect();
            if let Err(wrong) = validate(&input, &there, &devices) {
                let field = wrong.field.map(|field| match field {
                    WakeField::Name => self.name.focus_handle(cx),
                    WakeField::Time => self.at.focus_handle(cx),
                    WakeField::Repeat => self.repeat.focus_handle(cx),
                    WakeField::Then => self.stays.focus_handle(cx),
                });
                if let Some(field) = field {
                    field.focus(window, cx);
                }
                self.wrong = Some(wrong);
                return cx.notify();
            }
        }
        if self.saves.begins() {
            let set = Request::PowerSetWake { entry: input };
            let begun = data::act(set, |r| matches!(r, Reply::PowerWakes(_)).then_some(()), cx);
            Does::closes(begun, |form: &mut Self| &mut form.saves, window, cx);
        }
    }

    fn days(&self, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let day = |(i, (_, name)): (usize, (_, &'static str))| {
            let bit = 1 << i;
            Button::new(("day", i), Kind::Ordinary, name)
                .chosen(self.days & bit != 0)
                .on_click(cx.listener(move |form, _, _, cx| {
                    form.days ^= bit;
                    form.changed(cx);
                }))
        };
        let workdays = Button::new("workdays", Kind::Quiet, "Monday to Friday").on_click(cx.listener(|form, _, _, cx| {
            form.days = WORKDAYS;
            form.changed(cx);
        }));
        row(t.space.s1)
            .flex_wrap()
            .children(clock::DAYS.into_iter().enumerate().map(day))
            .child(workdays)
    }

    /// The saved computers, and those of this schedule that are gone, so that the person can take them out.
    fn devices(&self, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let all = column(t.space.s2).child(said(t.text.body, "Wake these computers"));
        // The whole answer is drawn, so that a list from earlier says so, and one that did not come why.
        all.child(data::all(&self.saved.read(cx).live).draw("saved-computers", |saved| self.choices(saved, cx), cx))
    }

    fn choices(&self, saved: &WolView, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let all = column(t.space.s2);
        let known = |id: &u64| saved.devices.iter().any(|device| device.id == *id);
        let ids = saved.devices.iter().map(|device| device.id);
        let ids: Vec<u64> = ids.chain(self.input.wake_devices.iter().copied().filter(|id| !known(id))).collect();
        if ids.is_empty() {
            let words = "No computers are saved yet. Add them on the tab Wake devices.";
            return all.child(said(t.text.label, words).text_color(t.colors.text_muted));
        }
        all.children(ids.into_iter().map(|id| {
            let on = self.input.wake_devices.contains(&id);
            let change = cx.listener(move |form: &mut Self, on: &bool, _, cx| {
                form.input.wake_devices.retain(|other| *other != id);
                if *on {
                    form.input.wake_devices.push(id);
                }
                form.changed(cx);
            });
            switch(
                ("wakes", id as usize),
                super::awake_model::capital(&device(id, &saved.devices)),
                "",
                (on, false),
                change,
                cx,
            )
        }))
    }
}

impl OwnButtons for Form {
    fn inside(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let wrong = |field| self.wrong.as_ref().filter(|w| w.field == field).map(|w| w.why.clone());
        let at = |field| wrong(Some(field));
        let whole = wrong(None).or_else(|| self.saves.problem.clone());
        let job = cx.listener(|form: &mut Self, on: &bool, _, cx| {
            form.input.job = on.then_some(DynoJob::SoftwareInventory);
            form.changed(cx);
        });
        let on = cx.listener(|form: &mut Self, on: &bool, _, cx| {
            form.input.enabled = *on;
            form.changed(cx);
        });
        let chooses = self.repeat.read(cx).chosen() == Some(DAYS);
        column(t.space.s3)
            .on_action(cx.listener(|form, _: &Confirm, window, cx| form.saves(window, cx)))
            .child(Field::text("schedule-name", "Name", &self.name, cx).wrong(at(WakeField::Name)))
            .child(Field::text("schedule-at", "Wake at", &self.at, cx).wrong(at(WakeField::Time)))
            .child(Field::choice("schedule-repeat", "How often", &self.repeat, cx).wrong(at(WakeField::Repeat)))
            .children(chooses.then(|| self.days(cx)))
            .child(
                Field::text("schedule-stays", "Then stay awake for (minutes)", &self.stays, cx)
                    .about("Empty: Dyno doesn't keep the computer awake.")
                    .wrong(at(WakeField::Then)),
            )
            .child(self.devices(cx))
            .child(switch("schedule-job", JOB, "", (self.input.job.is_some(), false), job, cx))
            .child(switch("schedule-on", "Switched on", "", (self.input.enabled, false), on, cx))
            .children(whole.map(|why| note("schedule-problem", Tone::Danger, why, cx)))
    }

    fn buttons(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let words = match (self.saves.now, self.input.id) {
            (true, _) => "Saving…",
            (false, None) => "Add schedule",
            (false, Some(_)) => "Save changes",
        };
        let save = Button::new("save-schedule", Kind::Main, words)
            .off(self.saves.now)
            .on_click(cx.listener(|form, _, window, cx| form.saves(window, cx)));
        row(Theme::get(cx).space.s2)
            .justify_end()
            .child(Button::new("cancel", Kind::Quiet, "Cancel").on_click(|_, window, _| window.remove_window()))
            .child(save)
    }
}

//! What to measure, and the run in progress.

use super::card::{small, trace_plot};
use super::choice::{amounts, drive_facts, has_before, measures, Adapter, LongWrite, Name, No, Picked, Preset};
use super::results::{liveness, passes, step};
use super::view::Benchmarks;
use crate::pages::parts::{card, column, note, row, said, title, Tone};
use dyno_core::bench::disk::refusal;
use dyno_core::bench::gpu::AdapterKind;
use dyno_core::bench::wire::Liveness;
use dyno_core::bench::{BenchKind, BenchOverview, BenchPhase, BenchProgress, MAX_LABEL};
use dyno_core::disk::volume::Volume;
use gpui::button::{Button, Kind};
use gpui::component::input::InputState;
use gpui::component::Disableable;
use gpui::field::Field;
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::toggle::Checkbox;
use gpui::{div, px, relative, App, Context, Div, Entity, FontWeight, ParentElement, SharedString, Styled};

/// What the person might change between the two runs.
const EXAMPLE: &str = if cfg!(target_os = "macos") {
    "Low Power Mode: Off"
} else if cfg!(windows) {
    "Power mode: High performance"
} else {
    "Power profile: Performance"
};

pub(super) fn change_hint() -> String {
    format!("What you are about to change, e.g. {EXAMPLE}")
}

/// Why the agent would not take this text as it is.
fn too_long(state: &Entity<InputState>, cx: &App) -> Option<String> {
    let long = state.read(cx).value().trim().chars().count() > MAX_LABEL;
    long.then(|| format!("A name has up to {MAX_LABEL} characters."))
}

fn adapter_word(kind: AdapterKind) -> &'static str {
    match kind {
        AdapterKind::Discrete => "discrete",
        AdapterKind::Integrated => "integrated",
        AdapterKind::Virtual => "virtual",
        AdapterKind::Cpu => "software",
        AdapterKind::Other => "other",
    }
}

/// The label of a tick box begins here, and so does what stands below it.
const LABEL: f32 = 20.0;

impl Benchmarks {
    /// A button of a row of which one is chosen.
    fn one_of(&self, id: String, label: String, chosen: bool, pick: impl Fn(&mut Picked) + 'static, cx: &Context<Self>) -> Button {
        Button::new(SharedString::from(id), Kind::Ordinary, label)
            .chosen(chosen)
            .on_click(cx.listener(move |page, _, _, cx| {
                pick(&mut page.picked);
                page.picked_anew(cx);
            }))
    }

    fn tick_box(&self, id: String, label: String, on: bool, pick: impl Fn(&mut Self) + 'static, cx: &Context<Self>) -> Checkbox {
        Checkbox::new(SharedString::from(id))
            .label(label)
            .checked(on)
            .on_change(cx.listener(move |page, _, _, cx| {
                pick(page);
                page.picked_anew(cx);
            }))
    }

    pub(super) fn run_card(&self, o: &BenchOverview, cx: &Context<Self>) -> Div {
        match &o.running {
            Some(run) => self.running_card(run, cx),
            None => self.form(o, cx),
        }
    }

    fn running_card(&self, run: &BenchProgress, cx: &Context<Self>) -> Div {
        let t = *Theme::get(cx);
        let quiet = run.liveness == Liveness::NotResponding;
        let cancel = Button::new("cancel-benchmark", if quiet { Kind::Main } else { Kind::Ordinary }, "Cancel")
            .on_click(cx.listener(|page, _, _, cx| page.cancel(cx)));
        let steps = run.kinds.iter().map(|kind| {
            let now = run.current == Some(*kind);
            let weight = if now { FontWeight::SEMIBOLD } else { FontWeight::NORMAL };
            let color = if now { t.accent.text } else { t.colors.text_muted };
            row(t.space.s2)
                .px(t.space.s3)
                .py(t.space.s1)
                .rounded(t.radius.control)
                .bg(if now { t.accent.tint } else { t.colors.surface_2 })
                .child(said(t.text.body, kind.title()).font_weight(weight))
                .child(said(t.text.label, step(run, *kind)).text_color(color))
        });
        let phase = run.phase.as_ref().map(|phase| {
            let (far, part) = passes(phase);
            let kind = run.current.map(|k| format!("{} · ", k.title())).unwrap_or_default();
            let done = div().h_full().w(relative(part)).rounded(t.radius.pill).bg(t.accent.fill);
            let whole = div().h(px(6.0)).w_full().rounded(t.radius.pill).bg(t.colors.surface_2).child(done);
            column(t.space.s1)
                .child(said(t.text.body, format!("{kind}{} · {far}", phase.label)))
                .child(whole)
        });
        let idle = "Keep the computer otherwise idle while this runs. Any other work lowers the numbers.";
        card(cx)
            .child(row(t.space.s2).child(title("Measuring", cx).flex_1()).child(cancel))
            .child(row(t.space.s2).flex_wrap().children(steps))
            .children(phase)
            .children(trace_plot("live-trace", &run.trace, cx))
            .children(liveness(run.liveness).map(|(words, tone)| note("bench-liveness", tone, words, cx)))
            .children(run.limited.clone().map(|why| note("bench-limited", Tone::Warning, why, cx)))
            .child(small(idle, cx))
    }

    fn form(&self, o: &BenchOverview, cx: &Context<Self>) -> Div {
        let t = *Theme::get(cx);
        let preset = self.picked.preset;
        let presets = Preset::ALL.map(|p| {
            let id = format!("preset {}", p.title());
            self.one_of(id, p.title().into(), preset == p, move |x| x.preset = p, cx)
        });
        let estimate = self.picked.estimate(&o.estimates, self.volumes(cx));
        card(cx)
            .child(title("Run", cx))
            .child(row(t.space.s1).flex_wrap().children(presets))
            .child(small(preset.says(), cx))
            .children((preset == Preset::Custom).then(|| self.kinds(o, cx)))
            .children(self.picked.picks_drives().then(|| self.drives(o, cx)))
            .children(self.picked.picks_adapter().then(|| self.adapter(cx)).flatten())
            .children((preset == Preset::Sustained).then(|| self.length(o, cx)))
            .children(estimate.map(|e| said(t.text.body, e)))
            .children(self.consent(cx))
            .child(self.name_and_run(o, cx))
            .child(self.around_a_change(o, cx))
    }

    fn kinds(&self, o: &BenchOverview, cx: &Context<Self>) -> Div {
        let t = *Theme::get(cx);
        let kinds = BenchKind::ALL.map(|kind| {
            let off = kind == BenchKind::Disk && !o.disk_test_enabled;
            let on = self.picked.own.contains(&kind);
            let turn = move |page: &mut Self| page.picked.turn_kind(kind);
            let tick = self.tick_box(format!("kind {}", kind.name()), kind.title().into(), on, turn, cx);
            // now: the state of this box while it is seen.
            let says = if off { "Off for now" } else { measures(kind) };
            column(px(0.0)).child(tick.disabled(off)).child(small(says, cx).pl(px(LABEL)))
        });
        column(t.space.s2).children(kinds)
    }

    fn drives(&self, o: &BenchOverview, cx: &Context<Self>) -> Div {
        let t = *Theme::get(cx);
        let network = || {
            Checkbox::new("network-drives")
                .label("Include network drives (the results are marked network)")
                .checked(self.picked.network)
                .on_change(cx.listener(|page, _, _, cx| {
                    page.turn_network(cx);
                    page.picked_anew(cx);
                }))
        };
        let sizes = (self.picked.preset == Preset::Custom).then(|| {
            let sizes = o.estimates.disk.iter().map(|d| {
                let mib = d.mib;
                let label = if mib >= 1024 {
                    format!("{} GB", mib / 1024)
                } else {
                    format!("{mib} MB")
                };
                self.one_of(format!("size {mib}"), label, self.picked.mib == mib, move |x| x.mib = mib, cx)
            });
            row(t.space.s1).child(small("Test file", cx)).children(sizes)
        });
        let all = |volumes: &[Volume]| {
            let none = "The system names no drive. Dyno tests the system drive.";
            column(t.space.s2)
                .children(volumes.is_empty().then(|| small(none, cx)))
                .children(volumes.iter().map(|v| self.drive(v, cx)))
                .children((!volumes.is_empty()).then(network))
        };
        column(t.space.s2)
            .child(said(t.text.body, "Drives to test").font_weight(FontWeight::MEDIUM))
            .child(self.drives_drawn(px(150.0), all, cx))
            .children(sizes)
            .children(amounts(&o.estimates).next().map(|first| self.long_write(o, first, cx)))
    }

    fn drive(&self, v: &Volume, cx: &Context<Self>) -> Div {
        let why_not = refusal(v, self.picked.network);
        let (volume, on) = (v.clone(), self.picked.has_drive(v));
        let facts = drive_facts(v, Region::get(cx));
        let facts = why_not.as_ref().map_or(facts.clone(), |why| format!("{facts} · {why}"));
        let turn = move |page: &mut Self| page.picked.turn_drive(&volume);
        let tick = self.tick_box(format!("drive {}", v.id), v.name.clone(), on, turn, cx);
        column(px(0.0))
            .child(tick.disabled(why_not.is_some()))
            .child(small(facts, cx).pl(px(LABEL)))
    }

    fn long_write(&self, o: &BenchOverview, first: u32, cx: &Context<Self>) -> Div {
        let t = *Theme::get(cx);
        let turn = move |page: &mut Self| {
            page.picked.long_write = match page.picked.long_write {
                Some(_) => None,
                None => Some(LongWrite::new(first)),
            }
        };
        let label = "Also test sustained write (past the drive's fast cache)";
        let ask = self.tick_box("long-write".into(), label.into(), self.picked.long_write.is_some(), turn, cx);
        let Some(write) = &self.picked.long_write else {
            return div().child(ask);
        };
        let amounts = amounts(&o.estimates).map(|gib| {
            // The yes was for the other amount.
            let pick = move |x: &mut Picked| x.long_write = Some(LongWrite::new(gib));
            self.one_of(format!("write {gib}"), format!("{gib} GB"), write.gib == gib, pick, cx)
        });
        let to = match self.picked.chosen() {
            [] => "the system drive",
            [_] => "the chosen drive",
            _ => "each chosen drive",
        };
        let sure = self.tick_box(
            "write-sure".into(),
            format!("Yes, write {} GB to {to}", write.gib),
            self.picked.is_sure(),
            |page| page.picked.turn_yes(),
            cx,
        );
        let says = self.picked.long_write_says(&o.estimates);
        column(t.space.s2)
            .child(ask)
            .children(says.map(|says| note("write-says", Tone::Warning, says, cx)))
            .child(row(t.space.s1).children(amounts))
            .child(sure)
    }

    fn adapter(&self, cx: &Context<Self>) -> Option<Div> {
        let t = *Theme::get(cx);
        let one = |id: String, label: String, adapter: Option<Adapter>| {
            let chosen = self.picked.adapter == adapter;
            self.one_of(id, label, chosen, move |x| x.adapter.clone_from(&adapter), cx)
        };
        let draw = |adapters: &Vec<dyno_core::bench::gpu::GpuAdapter>| {
            let all = adapters.iter().map(|a| {
                let label = format!("{} ({})", a.name, adapter_word(a.kind));
                one(format!("adapter {}", a.index), label, Some(a.into()))
            });
            row(t.space.s1)
                .flex_wrap()
                .child(small("Graphics adapter", cx))
                .child(one("adapter".into(), "Default".into(), None))
                .children(all)
        };
        match self.adapters_drawn(draw, cx) {
            Ok(drawn) => Some(div().child(drawn?)),
            Err(why) => {
                let tests = if self.picked.adapter.is_none() {
                    ", so the default one is tested"
                } else {
                    ""
                };
                let words = format!("The graphics adapters could not be listed{tests}. {why}");
                let again = Button::new("adapters-again", Kind::Quiet, "Try again");
                let again = again.on_click(cx.listener(|page, _, _, cx| page.picked_anew(cx)));
                Some(row(t.space.s2).child(small(words, cx).flex_1().min_w(px(0.0))).child(again))
            }
        }
    }

    fn length(&self, o: &BenchOverview, cx: &Context<Self>) -> Div {
        let t = *Theme::get(cx);
        let lengths = o.estimates.sustained_minutes.iter().map(|m| {
            let m = *m;
            self.one_of(
                format!("minutes {m}"),
                format!("{m} min"),
                self.picked.minutes == m,
                move |x| x.minutes = m,
                cx,
            )
        });
        let heat = format!(
            "Where Dyno can't read the temperature, the run is limited to {} minutes. It stops by itself if the processor stays close to its \
             critical temperature.",
            o.estimates.no_sensor_max_minutes
        );
        column(t.space.s2)
            .child(row(t.space.s1).child(small("Length", cx)).children(lengths))
            .child(small(heat, cx))
    }

    /// The agent asks before it measures on battery. The answer holds for this run.
    fn consent(&self, cx: &Context<Self>) -> Option<Div> {
        let t = *Theme::get(cx);
        let (_, question) = self.asks_first.as_ref()?;
        let yes = Button::new("on-battery", Kind::Main, "Run on battery")
            .off(!self.has_settled(cx))
            .on_click(cx.listener(|page, _, _, cx| page.run_on_battery(cx)));
        let no = Button::new("not-on-battery", Kind::Ordinary, "Don't run").on_click(cx.listener(|page, _, _, cx| {
            page.asks_first = None;
            cx.notify();
        }));
        let question = note("battery-question", Tone::Warning, question.clone(), cx);
        Some(column(t.space.s2).child(question).child(row(t.space.s2).child(yes).child(no)))
    }

    /// Why nothing can start like this, in words.
    fn blocked(&self, o: &BenchOverview, cx: &App) -> Option<String> {
        self.request(&self.picked_start(Name::default(), o, cx), cx)
            .err()
            .map(No::with_a_button)
    }

    fn name_and_run(&self, o: &BenchOverview, cx: &Context<Self>) -> Div {
        let t = *Theme::get(cx);
        let (long, why_not) = (too_long(&self.label, cx), self.blocked(o, cx));
        let kind = if self.asks_first.is_some() { Kind::Ordinary } else { Kind::Main };
        let run = Button::new("run-benchmarks", kind, "Run benchmarks")
            .off(long.is_some() || why_not.is_some() || !self.can_start(cx))
            .on_click(cx.listener(|page, _, _, cx| {
                let name = Name::of(&page.label.read(cx).value());
                page.start_picked(name, cx);
            }));
        let field = Field::text("run-name", "Name this run", &self.label, cx).wrong(long);
        let line = div().flex().items_end().gap(t.space.s3);
        column(t.space.s2)
            .child(line.child(div().flex_1().min_w(px(0.0)).child(field)).child(run))
            .children(why_not.map(|why| small(why, cx)))
    }

    fn around_a_change(&self, o: &BenchOverview, cx: &Context<Self>) -> Div {
        let t = *Theme::get(cx);
        let change = self.change.read(cx).value();
        let (long, before) = (too_long(&self.change, cx), has_before(&o.runs, &change));
        let ready = self.can_start(cx) && self.blocked(o, cx).is_none() && !change.trim().is_empty() && long.is_none();
        let one = |id: &'static str, label: &'static str, phase: BenchPhase, off: bool| {
            Button::new(id, Kind::Ordinary, label)
                .off(off)
                .on_click(cx.listener(move |page, _, _, cx| {
                    let name = Name::around(&page.change.read(cx).value(), phase);
                    page.start_picked(name, cx);
                }))
        };
        let steps = row(t.space.s2)
            .flex_wrap()
            .child(one("measure-before", "1. Measure before", BenchPhase::Before, !ready))
            .child(small("2. Make the change", cx))
            .child(one("measure-after", "3. Measure after", BenchPhase::After, !ready || !before));
        let field = Field::text("change-name", "Before and after a change", &self.change, cx).wrong(long);
        let all = column(t.space.s2).pt(t.space.s3).border_t_1().border_color(t.colors.hairline);
        all.child(field).child(steps)
    }
}

//! The newest result: each kind with its numbers, or why it has none.

use super::art::picture;
use super::results::{
    best, change, clock, ended, listed, load, may_be_cached, range, spread, sweep, sweep_says, title as name, took, trace_says, verdict,
    was_busy, with_unit, Spread,
};
use super::view::Benchmarks;
use crate::data;
use crate::pages::parts::{badge, card, column, note, row, said, text, title, Tone};
use crate::pages::words::moment;
use dyno_core::bench::cpu::TracePoint;
use dyno_core::bench::{BenchMetric, BenchRun, BenchStatus, KindResult, MetricDelta};
use gpui::button::{Button, Kind};
use gpui::chart::{Scale, Sparkline};
use gpui::number::{Region, Thousand};
use gpui::theme::Theme;
use gpui::tip::tip;
use gpui::{
    div, img, px, relative, App, Context, Div, FontWeight, InteractiveElement, ObjectFit, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled, StyledImage,
};
use jiff::tz::TimeZone;

const PLOT: f32 = 120.0;

pub(super) fn small(words: impl Into<SharedString>, cx: &App) -> Div {
    let t = Theme::get(cx);
    said(t.text.label, words).text_color(t.colors.text_muted)
}

/// A line. `beside` stands at its top and at its bottom, `below` from the left to the right.
fn plot(id: SharedString, line: (Vec<f64>, Scale), beside: [String; 2], below: Vec<String>, says: String, cx: &App) -> Div {
    let t = *Theme::get(cx);
    let (values, scale) = line;
    let slots = values.len();
    let line = Sparkline::new(id, says.clone(), values.into_iter().map(Some).collect(), slots)
        .scale(scale)
        .color(t.accent.fill)
        .area();
    let faint = |words: String| text(t.text.caption).text_color(t.colors.text_subtle).child(words);
    let beside = column(px(0.0))
        .h(px(PLOT))
        .justify_between()
        .items_end()
        .children(beside.map(faint));
    let back = div()
        .h(px(PLOT))
        .w_full()
        .p(t.space.s2)
        .rounded(t.radius.control)
        .bg(t.colors.surface_2);
    let below = div().flex().justify_between().children(below.into_iter().map(faint));
    let right = column(t.space.s1).flex_1().min_w(px(0.0)).child(back.child(line)).child(below);
    column(t.space.s1)
        .child(div().flex().gap(t.space.s2).child(beside).child(right))
        .child(small(says, cx))
}

/// The work of each second of a sustained run.
pub(super) fn trace_plot(id: impl Into<SharedString>, trace: &[TracePoint], cx: &App) -> Option<Div> {
    let region = Region::get(cx);
    let says = trace_says(trace, region)?;
    let values: Vec<f64> = trace.iter().map(|p| p.throughput).collect();
    let high = values.iter().copied().fold(0.0, f64::max);
    let seconds = trace.len() as u64;
    let below = [0, seconds / 2, seconds].map(clock).to_vec();
    let beside = [with_unit(high, "GFLOPS", region), "0".into()];
    Some(plot(id.into(), (values, Scale::Zero(None)), beside, below, says, cx))
}

/// The latency at each size, so that the caches show as steps.
fn sweep_plot(id: SharedString, metrics: &[BenchMetric], cx: &App) -> Option<Div> {
    let region = Region::get(cx);
    let points = sweep(metrics);
    let says = sweep_says(&points, region)?;
    let ns = || points.iter().map(|(_, ns)| *ns);
    let (low, high) = (ns().fold(f64::MAX, f64::min), ns().fold(0.0, f64::max));
    let size = |n: usize| region.size(points[n].0, Thousand::Memory);
    let below = vec![size(0), size(points.len() / 2), size(points.len() - 1)];
    let beside = [with_unit(high, "ns", region), with_unit(low, "ns", region)];
    // From the lowest value on, because a logarithm has no zero to start from.
    let values = ns().map(|ns| (ns / low).log10()).collect();
    Some(plot(id, (values, Scale::Zero(None)), beside, below, says, cx))
}

/// From the lowest to the highest repetition, and a mark at the middle one.
fn bar(of: Spread, cx: &App) -> Div {
    let t = Theme::get(cx);
    let part = div()
        .absolute()
        .h_full()
        .left(relative(of.low))
        .w(relative(of.high - of.low))
        .min_w(px(2.0))
        .rounded(t.radius.pill)
        .bg(t.accent.fill);
    let middle = div()
        .absolute()
        .left(relative(of.middle))
        .ml(px(-1.0))
        .top(px(-2.0))
        .w(px(2.0))
        .h(px(10.0))
        .bg(t.colors.text);
    div()
        .relative()
        .h(px(6.0))
        .w_full()
        .rounded(t.radius.pill)
        .bg(t.colors.surface_2)
        .child(part)
        .child(middle)
}

fn metric(n: usize, r: &KindResult, m: &BenchMetric, older: &[BenchRun], against: Option<&MetricDelta>, cx: &App) -> Div {
    let t = *Theme::get(cx);
    let region = Region::get(cx);
    let hinted =
        |id: &'static str, word: &'static str, why: &'static str| div().id((id, n)).child(badge(word, Tone::Warning, cx)).tooltip(tip(why));
    let unsteady = m
        .unsteady
        .then(|| hinted("unsteady", "Unsteady", "The repetitions differ by more than 10 %"));
    let cached = may_be_cached(r, m).then(|| {
        let why = "These reads may have come from the memory and not from the drive";
        hinted("cached", "Cached reads possible", why)
    });
    let head = row(t.space.s2)
        .flex_wrap()
        .child(said(t.text.body, m.label.clone()))
        .children(range(m, region).map(|r| small(r, cx)))
        .children(unsteady)
        .children(cached)
        .child(div().flex_1())
        .child(said(t.text.body, with_unit(m.value, &m.unit, region)).font_weight(FontWeight::SEMIBOLD));
    let against = against.map(|d| {
        let (word, tone) = verdict(d.verdict);
        let words = format!("{} compared with the run before", change(d, region));
        row(t.space.s2).child(badge(word, tone, cx)).child(small(words, cx))
    });
    column(t.space.s1)
        .child(head)
        .children(spread(m, best(older, r.kind, m)).map(|s| bar(s, cx)))
        .children(against)
}

impl Benchmarks {
    /// The run at this place of the saved ones.
    pub(super) fn result_card(&self, runs: &[BenchRun], at: usize, cx: &Context<Self>) -> Stateful<Div> {
        let (run, older) = (&runs[at], &runs[at + 1..]);
        let t = *Theme::get(cx);
        let region = Region::get(cx);
        let day = moment(run.started_at, data::standing(cx).time(), &TimeZone::system(), region);
        let against = self.against(run, older.first(), cx);
        let head = row(t.space.s2)
            .child(title(run.label.clone(), cx).flex_1().min_w(px(0.0)).truncate())
            .child(small(day.clone(), cx));
        let busy = was_busy(run).then(|| badge("Busy computer: the numbers may be low", Tone::Warning, cx));
        let old = "Measured the old way (Dyno 1.0). It isn't compared with newer runs.";
        let compared = older.first().filter(|_| against.is_some()).map(|before| {
            let when = moment(before.started_at, data::standing(cx).time(), &TimeZone::system(), region);
            let label = &before.label;
            let words = format!("Compared with “{label}” ({when}). A change counts only when it is larger than the spread of both runs.");
            small(words, cx)
        });
        let earlier = "This is an earlier run. The new one is still measuring.";
        let legend =
            "Each bar shows the range of a number's repetitions, on a scale from 0 to the highest repetition or your best earlier run, \
                      whichever is larger. The mark is the median.";
        let results = run.results.iter().enumerate();
        // What stands in it belongs to this run: "Retry" of another one is another button.
        card(cx)
            .id(SharedString::from(format!("run {}", run.id)))
            .child(head)
            .children(self.running(cx).map(|_| small(earlier, cx)))
            .children(run.old_way.then(|| small(old, cx)))
            .child(row(t.space.s2).flex_wrap().child(small(load(run, region), cx)).children(busy))
            .children(run.limited.clone().map(|why| note("run-limited", Tone::Warning, why, cx)))
            .children(compared)
            .children(self.against_unknown(cx).map(|why| {
                let again = Button::new("compare-again", Kind::Quiet, "Try again");
                let again = again.on_click(cx.listener(|page, _, _, cx| page.compares_again(cx)));
                row(t.space.s2).child(small(why, cx).flex_1().min_w(px(0.0))).child(again)
            }))
            .children(results.map(|(n, r)| self.result(n, run, r, older, against, cx)))
            .child(small(legend, cx))
    }

    fn result(
        &self,
        n: usize,
        run: &BenchRun,
        r: &KindResult,
        older: &[BenchRun],
        against: Option<&[MetricDelta]>,
        cx: &Context<Self>,
    ) -> Div {
        let t = *Theme::get(cx);
        let art = picture(r.kind);
        let wide = 120.0;
        let high = (wide * art.height / art.width).min(72.0);
        let art = img(art.picture(t.look.scheme, 1.0))
            .w(px(wide))
            .h(px(high))
            .object_fit(ObjectFit::Contain);
        let body = column(t.space.s3).flex_1().min_w(px(0.0)).child(title(name(r), cx));
        let trace = trace_plot(format!("trace {n}"), &r.trace, cx);
        let body = match &r.status {
            BenchStatus::Done { metrics } => {
                let delta = |m: &BenchMetric| against?.iter().find(|d| d.kind == r.kind && d.id == m.id);
                body.children(
                    listed(metrics)
                        .enumerate()
                        .map(|(i, m)| metric(n * 1000 + i, r, m, older, delta(m), cx)),
                )
                .children(sweep_plot(format!("sweep {n}").into(), metrics, cx))
                .children(trace)
                .child(small(format!("Took {}", took(r)), cx))
            }
            _ => {
                let kept = trace
                    .is_some()
                    .then(|| small("The points measured before it stopped are kept.", cx));
                body.children(self.without_numbers(n, run, r, cx))
                    .children(trace)
                    .children(kept)
                    .children(self.folder_button(n, run, r, cx))
            }
        };
        div()
            .flex()
            .gap(t.space.s4)
            .pt(t.space.s3)
            .border_t_1()
            .border_color(t.colors.hairline)
            .child(div().flex_none().w(px(wide)).child(art))
            .child(body.children(self.details(n, r, cx)))
    }

    /// Why a kind has no numbers, and "Retry" where that can help.
    fn without_numbers(&self, n: usize, run: &BenchRun, r: &KindResult, cx: &Context<Self>) -> Option<Div> {
        let t = *Theme::get(cx);
        let day = moment(run.started_at, data::standing(cx).time(), &TimeZone::system(), Region::get(cx));
        let ended = ended(&r.status, &day)?;
        let again = ended.again.then(|| {
            let (run, r) = (run.clone(), r.clone());
            Button::new(SharedString::from(format!("retry {n}")), Kind::Ordinary, "Retry")
                .off(!self.can_start(cx))
                .on_click(cx.listener(move |page, _, _, cx| page.retry(&run, &r, cx)))
        });
        let line = row(t.space.s2)
            .child(badge(ended.how, ended.tone, cx))
            .child(said(t.text.body, ended.why).flex_1().min_w(px(0.0)));
        Some(line.children(again))
    }

    /// Nobody may write to the top of this drive, so the person chooses a folder.
    fn folder_button(&self, n: usize, run: &BenchRun, r: &KindResult, cx: &Context<Self>) -> Option<Div> {
        let device = r.device.clone().filter(|_| r.needs_folder)?;
        let (run, r) = (run.clone(), r.clone());
        let words = format!("Choose a folder on {device} and run again");
        let button = Button::new(SharedString::from(format!("folder {n}")), Kind::Ordinary, words)
            .off(!self.can_start(cx))
            .on_click(cx.listener(move |page, _, _, cx| page.run_in_a_folder(&run, &r, cx)));
        Some(row(px(0.0)).child(button))
    }

    fn details(&self, n: usize, r: &KindResult, cx: &Context<Self>) -> Option<Div> {
        if r.details.is_empty() {
            return None;
        }
        let t = *Theme::get(cx);
        let open = self.opened.contains(&n);
        let words = if open { "Hide how it was measured" } else { "How it was measured" };
        let turn = cx.listener(move |page: &mut Self, _, _, cx| {
            if !page.opened.remove(&n) {
                page.opened.insert(n);
            }
            cx.notify();
        });
        let button = Button::new(SharedString::from(format!("details {n}")), Kind::Quiet, words).on_click(turn);
        let lines = r.details.iter().filter(|_| open).map(|d| small(d.clone(), cx));
        Some(column(t.space.s1).child(row(px(0.0)).child(button)).children(lines))
    }
}

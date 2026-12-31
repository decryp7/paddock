//! How long the computer took to start, and what slowed it.

use super::lines::{answered, fixed, list, number, wide, words, Holds, List};
use crate::data::{self, Asked, Counts, From, How, Question};
use crate::pages::parts::{card, column, note, row, said, text, title, Tone};
use crate::pages::words::{duration, moment, NOTHING};
use dyno_core::extras::boot::{BootReport, BootRow};
use dyno_core::jobs::{JobOutput, JobSpec};
use dyno_core::time::Timestamp;
use gpui::chart::{Bar, Bars};
use gpui::component::scroll::ScrollableElement;
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{div, px, AnyElement, App, Context, Entity, FontWeight, IntoElement, ParentElement, Render, Styled, Subscription, Window};
use jiff::tz::TimeZone;
use paddock_desktop::state::Instead;

/// So many start-ups are compared.
const BARS: usize = 12;

/// On the first day.
pub(super) const NOTHING_RECORDED: &str = "Dyno has not recorded a start-up yet. It does so when it starts soon after the computer.";

/// The tab.
pub(super) struct Boot {
    read: Entity<Asked<Starts>>,
    slowest: List,
    _hears: [Subscription; 2],
}

/// How the computer started.
#[derive(Debug, Clone, PartialEq)]
struct Starts;

impl Question for Starts {
    type Answer = BootReport;
    const COUNTS: Counts = Counts::Once;

    fn how(&self) -> How<BootReport> {
        How::Job(JobSpec::BootAnalysis, |output| match output {
            JobOutput::Boot(answer) => Some(*answer),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "the start-ups".into()
    }

    fn from(_: &BootReport) -> From {
        From::Asked
    }
}

impl Boot {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let columns = vec![
            wide("name", "Service or program", 1.0).always(),
            fixed("delay", "Delay", 130.0).number(),
        ];
        let read = Asked::<Starts>::kept(cx);
        read.update(cx, |read, cx| read.first(Starts, cx));
        let mut tab = Self {
            slowest: list(columns, None, "", cx),
            _hears: super::hears(&read, Self::sees, cx),
            read,
        };
        tab.sees(cx);
        tab
    }

    fn sees(&mut self, cx: &mut Context<Self>) {
        let region = Region::get(cx);
        let steps = answered(&self.read, cx).map(|r| &*r.slowest).unwrap_or_default();
        let lines = steps
            .iter()
            .map(|step| vec![words(step.name.clone()), number(Some(step.secs.into()), |s| seconds(s, region))])
            .collect();
        self.slowest.holds_lines(lines, cx);
        cx.notify();
    }

    fn report(&self, report: &BootReport, cx: &App) -> AnyElement {
        let (t, region, zone, now) = (Theme::get(cx), Region::get(cx), TimeZone::system(), data::standing(cx).time());
        let again = self.read.read(cx).refresh("read-boot");
        if report.boots.is_empty() && report.last_total_secs.is_none() {
            let why = report
                .steps_unavailable
                .clone()
                .unwrap_or_else(|| "The system has not kept a record of recent start-ups that Dyno can read.".into());
            return column(t.space.s3)
                .child(row(px(0.0)).child(again))
                .child(Instead::away("no-boots", "No start-up history yet", why).into_any_element())
                .into_any_element();
        }
        let mut last = row(t.space.s4).flex_wrap();
        last = match report.boots.first() {
            Some(boot) => {
                last.child(text(t.text.display).font_weight(FontWeight::SEMIBOLD).child(took(boot, region)))
                    .child(column(t.space.s0).child(title("Last recorded start-up", cx)).child(
                        said(t.text.body, format!("Started {}", moment(boot.at, now, &zone, region))).text_color(t.colors.text_muted),
                    ))
            }
            None => last.child(said(t.text.body, NOTHING_RECORDED).flex_1().min_w(px(200.0))),
        };
        let last = last
            .children(report.verdict.clone().map(|v| said(t.text.body, v).flex_1().min_w(px(200.0))))
            .child(again);
        let total = this_one(report, region, |at| moment(at, now, &zone, region)).map(|words| said(t.text.body, words));
        let bars = bars(&report.boots, region, |boot| moment(boot.at, now, &zone, region));
        let chart = (bars.len() >= 2).then(|| {
            card(cx)
                .child(title("Time until the system was up", cx))
                .child(said(t.text.body, "The newest start-up first.").text_color(t.colors.text_muted))
                .child(Bars::new("boots", bars))
        });
        let why = report
            .steps_unavailable
            .clone()
            .map(|why| note("no-steps", Tone::Info, why, cx).into_any_element());
        let slowest = if !report.slowest.is_empty() {
            let high = self.slowest.read(cx).whole_height(cx);
            Some(div().h(high).flex_none().child(self.slowest.clone()).into_any_element())
        } else if why.is_none() {
            Some(
                Instead::nothing(
                    "nothing-slow",
                    "Nothing slowed this start-up",
                    "No service or program was reported as slow.",
                )
                .into_any_element(),
            )
        } else {
            None
        };
        let inside = column(t.space.s4)
            .child(last)
            .children(total)
            .children(chart)
            .child(title("What slowed start-up", cx))
            .children(slowest)
            .children(why);
        div().size_full().overflow_y_scrollbar().child(inside).into_any_element()
    }
}

impl Render for Boot {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.read.read(cx).draw("boot", |report| self.report(report, cx), cx))
    }
}

/// "47.2 s", "1 min 12 s".
fn seconds(seconds: f64, region: &Region) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        NOTHING.into()
    } else if seconds < 59.95 {
        format!("{}\u{a0}s", region.number(seconds, 1))
    } else {
        duration(seconds.round() as u64)
    }
}

/// How long the last start-up took that Dyno recorded.
fn took(boot: &BootRow, region: &Region) -> String {
    boot.secs().map_or_else(|| NOTHING.into(), |s| seconds(s.into(), region))
}

/// What the system says of the start-up since which it runs. Dyno may not have recorded that one, so it stands apart.
fn this_one(report: &BootReport, region: &Region, when: impl Fn(Timestamp) -> String) -> Option<String> {
    let took = seconds(report.last_total_secs?.into(), region);
    Some(match report.started {
        Some(at) => format!("The system says that the start-up of {} took {took}.", when(at)),
        None => format!("The system says that a start-up took {took}, but not which one."),
    })
}

/// The start-ups whose time is known, the newest first.
fn bars(boots: &[BootRow], region: &Region, name: impl Fn(&BootRow) -> String) -> Vec<Bar> {
    let known = boots.iter().filter_map(|boot| Some((boot, f64::from(boot.boot_secs?))));
    known
        .take(BARS)
        .map(|(boot, secs)| Bar::new(name(boot), secs, seconds(secs, region)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::tests::{british, plain};
    use super::*;
    use dyno_core::time::Timestamp;

    fn boot(at: i64, boot_secs: Option<f32>) -> BootRow {
        BootRow {
            at: Timestamp(at),
            boot_secs,
            ready_secs: None,
        }
    }

    #[test]
    fn a_time_is_short_and_never_nonsense() {
        let all = [0.0, 47.24, 59.94, 59.96, 72.0, 3600.0, -1.0, f64::NAN].map(|s| plain(&seconds(s, &british())));
        assert_eq!(all, ["0.0 s", "47.2 s", "59.9 s", "1 min", "1 min 12 s", "1 h", "–", "–"]);
    }

    /// The computer waited at the login screen this morning, so Dyno recorded only an earlier start-up (380).
    #[test]
    fn the_recorded_start_up_and_the_latest_one_are_never_mixed() {
        let says = |total, boots: &[Option<f32>]| {
            let report = BootReport {
                boots: boots.iter().map(|secs| boot(1, *secs)).collect(),
                last_total_secs: total,
                started: Some(Timestamp(5)),
                ..BootReport::default()
            };
            let r = &british();
            (
                plain(&took(&report.boots[0], r)),
                this_one(&report, r, |_| "08:12".into()).map(|words| plain(&words)),
            )
        };
        let system = Some("The system says that the start-up of 08:12 took 16.5 s.".to_owned());
        assert_eq!(says(Some(16.5), &[Some(30.0)]), ("30.0 s".into(), system.clone()));
        assert_eq!(says(None, &[Some(30.0), Some(40.0)]), ("30.0 s".into(), None));
        assert_eq!(
            says(Some(16.5), &[None, Some(40.0)]),
            ("–".into(), system),
            "the one before it says nothing about it"
        );
        // When the computer started isn't known, so which start-up it was isn't either.
        let unknown = BootReport {
            last_total_secs: Some(16.5),
            ..BootReport::default()
        };
        assert_eq!(
            this_one(&unknown, &british(), |_| unreachable!())
                .map(|words| plain(&words))
                .as_deref(),
            Some("The system says that a start-up took 16.5 s, but not which one.")
        );
        // As the sentence beside it, which compares the same number.
        let mut ready = boot(1, Some(10.0));
        ready.ready_secs = Some(47.0);
        assert_eq!(plain(&took(&ready, &british())), "47.0 s");
    }

    #[test]
    fn only_known_times_have_a_bar_and_at_most_twelve() {
        let named = |boots: &[BootRow]| {
            let names = std::cell::RefCell::new(Vec::new());
            let bars = bars(boots, &british(), |boot| {
                names.borrow_mut().push(boot.at.millis());
                String::new()
            });
            assert_eq!(bars.len(), names.borrow().len());
            names.into_inner()
        };
        assert_eq!(named(&[boot(3, Some(1.0)), boot(2, None), boot(1, Some(2.0))]), [3, 1]);
        let many: Vec<_> = (0..20).map(|n| boot(n, Some(1.0))).collect();
        assert_eq!(named(&many), (0..12).collect::<Vec<_>>());
    }
}

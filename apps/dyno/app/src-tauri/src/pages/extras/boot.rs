//! How long the computer took to start, and what slowed it.

use crate::data::{self, Asked, Counts, From, How, Question};
use crate::pages::lines::{answered, fixed, hears, list, number, wide, words, Holds, List};
use crate::pages::parts::{card, column, note, row, said, text, title, Tone};
use crate::pages::words::{duration, moment, Short};
use dyno_core::extras::boot::{BootReport, BootRow, Compared, SystemBoot, Than, Until};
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
pub(super) struct Starts;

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
            _hears: hears(&read, Self::sees, cx),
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
            .map(|step| vec![words(step.name.clone()), number(step.secs.into(), |s| seconds(s, region))])
            .collect();
        self.slowest.holds_lines(lines, cx);
        cx.notify();
    }

    fn report(&self, report: &BootReport, cx: &App) -> AnyElement {
        let (t, region, zone, now) = (Theme::get(cx), Region::get(cx), TimeZone::system(), data::standing(cx).time());
        let again = self.read.read(cx).refresh("read-boot");
        if report.boots.is_empty() && report.system.is_none() {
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
        last =
            match report.boots.first() {
                Some(boot) => last
                    .child(
                        text(t.text.display)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(took(boot, region).draw("boot-took", cx)),
                    )
                    .child(column(t.space.s0).child(title("Last recorded start-up", cx)).child(
                        said(t.text.body, format!("Started {}", moment(boot.at, now, &zone, region))).text_color(t.colors.text_muted),
                    )),
                None => last.child(said(t.text.body, NOTHING_RECORDED).flex_1().min_w(px(200.0))),
            };
        let last = last
            .children(report.boots.first().map(|boot| {
                let words = [report.verdict.and_then(|v| compared(boot, v, region)), Some(measured(boot).into())];
                said(t.text.body, words.into_iter().flatten().collect::<Vec<_>>().join(" "))
                    .flex_1()
                    .min_w(px(200.0))
            }))
            .child(again);
        let total = report.system.as_ref().map(|boot| {
            let words = by_the_system(boot, region, |at| moment(at, now, &zone, region));
            said(t.text.body, words).text_color(t.colors.text_muted)
        });
        let bars = bars(&report.boots, region, |boot| moment(boot.at, now, &zone, region));
        let chart = (bars.len() >= 2).then(|| {
            card(cx)
                .child(title("Time until Dyno itself had started", cx))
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
            .children(chart)
            .child(column(t.space.s0).child(title("What slowed start-up", cx)).children(total))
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
        "not known".into()
    } else if seconds < 59.95 {
        format!("{}\u{a0}s", region.number(seconds, 1))
    } else {
        duration(seconds.round() as u64)
    }
}

/// How long the last start-up took that Dyno recorded.
fn took(boot: &BootRow, region: &Region) -> Short {
    Short::or(
        boot.secs().map(|s| seconds(s.into(), region)),
        "Dyno did not see how long this start-up took.",
    )
}

/// Beside the usual one, with the numbers written as the large one is.
fn compared(boot: &BootRow, verdict: Compared, region: &Region) -> Option<String> {
    let (last, usual) = (seconds(boot.secs()?.into(), region), seconds(verdict.usual_secs.into(), region));
    Some(match verdict.is {
        Than::Slower { percent } => format!("It took {last}, {percent}\u{a0}% longer than the usual {usual}."),
        Than::Faster => format!("It took {last}, faster than the usual {usual}."),
        Than::Usual => format!("It took {last}, about the usual {usual}."),
    })
}

/// Where Dyno stopped its clock. The system stops its own at another moment (406).
fn measured(boot: &BootRow) -> &'static str {
    match (boot.ready_secs, boot.boot_secs) {
        (Some(_), _) => "Dyno measures until the processor has calmed down.",
        (None, Some(_)) => "Dyno measures until it has started itself.",
        (None, None) => "Dyno does not know how long it took.",
    }
}

/// What the system says of a start-up, and of which one. Dyno may not have recorded that one, so it stands apart.
fn by_the_system(boot: &SystemBoot, region: &Region, moment: impl Fn(Timestamp) -> String) -> String {
    let which = boot
        .at
        .map_or_else(|| "This start-up".into(), |at| format!("Started {}", moment(at)));
    let Some(secs) = boot.secs else {
        return format!("{which}. The system did not write how long it took.");
    };
    let secs = seconds(secs.into(), region);
    match boot.until {
        Until::Services => format!("{which}. Linux measured {secs} until all services had been started."),
        Until::Idle => format!("{which}. Windows measured {secs} until the desktop was there and the computer was idle again."),
    }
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
        assert_eq!(
            all,
            ["0.0 s", "47.2 s", "59.9 s", "1 min", "1 min 12 s", "1 h", "not known", "not known"]
        );
    }

    /// The computer waited at the login screen this morning, so Dyno recorded only an earlier start-up (380). And even of one start-up the
    /// two numbers differ, because they end at different moments (406).
    #[test]
    fn the_recorded_start_up_and_that_of_the_system_say_what_they_are() {
        let r = &british();
        let system = |at: Option<i64>, secs, until| {
            let at = at.map(Timestamp);
            plain(&by_the_system(&SystemBoot { at, secs, until }, r, |at| {
                format!("day {}", at.millis())
            }))
        };
        assert_eq!(
            system(Some(7), Some(41.2), Until::Idle),
            "Started day 7. Windows measured 41.2 s until the desktop was there and the computer was idle again."
        );
        assert_eq!(
            system(None, Some(16.5), Until::Services),
            "This start-up. Linux measured 16.5 s until all services had been started."
        );
        assert_eq!(
            system(Some(7), None, Until::Idle),
            "Started day 7. The system did not write how long it took."
        );
        let mut ready = boot(1, Some(10.0));
        assert_eq!(
            (&*plain(&took(&ready, r).text()), measured(&ready)),
            ("10.0 s", "Dyno measures until it has started itself.")
        );
        ready.ready_secs = Some(47.0);
        assert_eq!(
            (&*plain(&took(&ready, r).text()), measured(&ready)),
            ("47.0 s", "Dyno measures until the processor has calmed down.")
        );
        let none = boot(1, None);
        assert_eq!(
            (&*plain(&took(&none, r).text()), measured(&none)),
            ("not known", "Dyno does not know how long it took.")
        );
    }

    /// One number has one form: 16.5 s never stands beside "took 17 s".
    #[test]
    fn the_sentence_writes_its_numbers_as_the_large_one_is_written() {
        let says = |secs, usual_secs, is| compared(&boot(1, secs), Compared { usual_secs, is }, &british()).map(|words| plain(&words));
        let words = |text: &str| Some(text.to_owned());
        assert_eq!(
            says(Some(16.5), 13.6, Than::Usual),
            words("It took 16.5 s, about the usual 13.6 s.")
        );
        assert_eq!(
            says(Some(9.94), 20.0, Than::Faster),
            words("It took 9.9 s, faster than the usual 20.0 s.")
        );
        assert_eq!(
            says(Some(90.0), 42.0, Than::Slower { percent: 114 }),
            words("It took 1 min 30 s, 114 % longer than the usual 42.0 s.")
        );
        assert_eq!(says(None, 42.0, Than::Usual), None);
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

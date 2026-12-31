//! What each app sent, received and cost in energy.

use crate::data::{Asked, Counts, From, How, Question};
use crate::pages::lines::{answered, fixed, hears, left_out, list, number_or, wide, words, Holds, Line, List};
use crate::pages::parts::{column, note, row, said, Tone};
use crate::pages::words::memory;
use dyno_core::extras::usage::{AppUsageRow, UsageReport};
use dyno_core::jobs::{JobOutput, JobSpec};
use gpui::number::Region;
use gpui::table::{Column, Order, Sort};
use gpui::theme::Theme;
use gpui::{div, px, AnyElement, App, Context, Entity, IntoElement, ParentElement, Render, Styled, Subscription, Window};
use paddock_desktop::state::Instead;

/// The tab.
pub(super) struct Apps {
    read: Entity<Asked<Usage>>,
    list: List,
    /// What the columns of the list were made for.
    measured: Measured,
    _hears: [Subscription; 2],
}

/// What this computer can measure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Measured {
    network: bool,
    energy: bool,
}

impl Measured {
    fn of(report: Option<&UsageReport>) -> Self {
        Self {
            network: report.is_none_or(|r| r.network_unavailable.is_none()),
            energy: report.is_none_or(|r| r.energy_unavailable.is_none()),
        }
    }

    fn columns(self) -> Vec<Column> {
        let number = |id, title| fixed(id, title, 140.0).number().sorts(Order::Down);
        let mut columns = vec![wide("app", "App", 1.0).always().sorts(Order::Up)];
        if self.network {
            columns.extend([number("received", "Received"), number("sent", "Sent")]);
        }
        if self.energy {
            columns.push(number("energy", "Energy impact"));
        }
        columns
    }

    /// The largest first, of what stands there first.
    fn sort(self) -> Sort {
        let (column, order) = match self {
            Measured { network: true, .. } => ("received", Order::Down),
            Measured { energy: true, .. } => ("energy", Order::Down),
            _ => ("app", Order::Up),
        };
        Sort { column, order }
    }

    /// What the numbers mean.
    fn about(self) -> String {
        let traffic = self.network.then_some("Traffic is counted since each app started.");
        let energy = "Energy impact is the system's own score at the time of the reading. A higher one uses the battery up sooner. Only the 40 processes with the highest score are counted.";
        let energy = self.energy.then_some(energy);
        traffic.into_iter().chain(energy).collect::<Vec<_>>().join(" ")
    }

    fn line(self, app: &AppUsageRow, region: &Region) -> Line {
        let bytes = |n: Option<u64>| number_or(n.map(|n| n as f64), NOT_MEASURED, |_| memory(n.unwrap_or_default(), region));
        let mut line = vec![words(app.app.clone())];
        if self.network {
            line.extend([bytes(app.bytes_in), bytes(app.bytes_out)]);
        }
        if self.energy {
            line.push(number_or(app.energy_impact.map(f64::from), NOT_MEASURED, |n| region.number(n, 1)));
        }
        line
    }

    fn list(self, cx: &mut App) -> List {
        list(self.columns(), Some(self.sort()), "", cx)
    }
}

/// Why the list is empty although something was measured. What could not be measured has its own note.
fn no_apps(report: &UsageReport) -> Option<&'static str> {
    if !report.apps.is_empty() {
        return None;
    }
    match (Measured::of(Some(report)).network, Measured::of(Some(report)).energy) {
        (true, true) => Some("Dyno has no network or energy numbers for any app yet."),
        (true, false) => Some("Dyno has no network numbers for any app yet."),
        (false, true) => Some("Dyno has no energy numbers for any app yet."),
        (false, false) => None,
    }
}

/// What the apps used.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Usage;

/// Of an app that the system names in one of its two lists only.
const NOT_MEASURED: &str = "The system gave no number for this app.";

impl Question for Usage {
    type Answer = UsageReport;
    const COUNTS: Counts = Counts::Once;

    fn how(&self) -> How<UsageReport> {
        How::Job(JobSpec::AppUsage, |output| match output {
            JobOutput::AppUsage(answer) => Some(*answer),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "the apps".into()
    }

    fn from(_: &UsageReport) -> From {
        From::Asked
    }
}

impl Apps {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let read = Asked::<Usage>::kept(cx);
        read.update(cx, |read, cx| read.first(Usage, cx));
        let measured = Measured::of(answered(&read, cx));
        let mut tab = Self {
            list: measured.list(cx),
            measured,
            _hears: hears(&read, Self::sees, cx),
            read,
        };
        tab.sees(cx);
        tab
    }

    fn sees(&mut self, cx: &mut Context<Self>) {
        let report = answered(&self.read, cx);
        let measured = Measured::of(report);
        let lines = report.map(|r| r.apps.iter().map(|app| measured.line(app, Region::get(cx))).collect());
        if measured != self.measured {
            (self.measured, self.list) = (measured, measured.list(cx));
        }
        self.list.holds_lines(lines.unwrap_or_default(), cx);
        cx.notify();
    }

    fn report(&self, report: &UsageReport, cx: &App) -> AnyElement {
        let t = Theme::get(cx);
        let missing = [
            ("no-network", "Network traffic", &report.network_unavailable),
            ("no-energy", "Energy impact", &report.energy_unavailable),
        ];
        let notes = missing.into_iter().filter_map(|(id, what, why)| {
            let words = format!("{what} is not available: {}", why.as_ref()?);
            Some(note(id, Tone::Info, words, cx))
        });
        let cut = cut(report, self.measured.network, Region::get(cx)).map(|words| note("cut-apps", Tone::Info, words, cx));
        let body = match no_apps(report) {
            Some(more) => Some(Instead::nothing("no-apps", "No app activity to show", more).into_any_element()),
            None if report.apps.is_empty() => None,
            None => Some(div().flex_1().min_h(px(0.0)).child(self.list.clone()).into_any_element()),
        };
        column(t.space.s3)
            .size_full()
            .children(notes)
            .children(cut)
            .child(
                row(t.space.s3)
                    .child(
                        said(t.text.body, self.measured.about())
                            .flex_1()
                            .min_w(px(0.0))
                            .text_color(t.colors.text_muted),
                    )
                    .child(self.read.read(cx).refresh("read-apps")),
            )
            .children(body)
            .into_any_element()
    }
}

impl Render for Apps {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.read.read(cx).draw("apps", |report| self.report(report, cx), cx))
    }
}

/// The agent lists only the first apps.
fn cut(report: &UsageReport, by_traffic: bool, region: &Region) -> Option<String> {
    let most = if by_traffic {
        "the most traffic"
    } else {
        "the highest energy impact"
    };
    let listed = region.number(report.apps.len() as f64, 0);
    (report.left_out > 0).then(|| format!("Only the {listed} apps with {most} are listed{}", left_out(report.left_out, region)))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{british, line};
    use super::*;

    #[test]
    fn only_what_was_measured_has_a_column() {
        let app = AppUsageRow {
            app: "Player".into(),
            bytes_in: Some(2_097_152),
            bytes_out: None,
            energy_impact: Some(3.26),
        };
        let of = |network: bool, energy: bool| {
            let why = |there: bool| (!there).then(|| "No tool.".to_string());
            let measured = Measured::of(Some(&UsageReport {
                network_unavailable: why(network),
                energy_unavailable: why(energy),
                ..UsageReport::default()
            }));
            let columns: Vec<_> = measured.columns().iter().map(|c| c.id).collect();
            let sort = measured.sort();
            assert!(columns.contains(&sort.column), "{sort:?}");
            (columns.join(" "), line(&measured.line(&app, &british())), sort.column)
        };
        assert_eq!(
            of(true, true),
            (
                "app received sent energy".into(),
                "Player | 2 MB | not known | 3.3".into(),
                "received"
            )
        );
        assert_eq!(
            of(true, false),
            ("app received sent".into(), "Player | 2 MB | not known".into(), "received")
        );
        assert_eq!(of(false, true), ("app energy".into(), "Player | 3.3".into(), "energy"));
        assert_eq!(of(false, false), ("app".into(), "Player".into(), "app"));
    }

    #[test]
    fn an_empty_list_says_what_was_measured() {
        let says = |network: bool, energy: bool, apps: usize| {
            let why = |there: bool| (!there).then(|| "No tool.".to_string());
            no_apps(&UsageReport {
                network_unavailable: why(network),
                energy_unavailable: why(energy),
                apps: vec![
                    AppUsageRow {
                        app: "Player".into(),
                        bytes_in: None,
                        bytes_out: None,
                        energy_impact: None
                    };
                    apps
                ],
                left_out: 0,
            })
        };
        assert_eq!(says(true, true, 0), Some("Dyno has no network or energy numbers for any app yet."));
        assert_eq!(says(true, false, 0), Some("Dyno has no network numbers for any app yet."));
        assert_eq!(says(false, true, 0), Some("Dyno has no energy numbers for any app yet."));
        assert_eq!(says(false, false, 0), None, "the two notes say it");
        assert_eq!(says(true, true, 1), None);
    }

    #[test]
    fn a_list_that_was_cut_says_how_many_are_left_out() {
        let app = AppUsageRow {
            app: "Player".into(),
            bytes_in: None,
            bytes_out: None,
            energy_impact: None,
        };
        let says = |left_out, by_traffic| {
            let report = UsageReport {
                apps: vec![app.clone(); 30],
                left_out,
                ..UsageReport::default()
            };
            cut(&report, by_traffic, &super::super::tests::british())
        };
        assert_eq!(says(0, true), None);
        assert_eq!(
            says(12, true).unwrap(),
            "Only the 30 apps with the most traffic are listed, 12 more are not."
        );
        assert_eq!(
            says(1, false).unwrap(),
            "Only the 30 apps with the highest energy impact are listed, 1 more is not."
        );
    }

    #[test]
    fn only_what_was_measured_is_explained() {
        let says = |network, energy| Measured { network, energy }.about();
        assert_eq!(says(true, false), "Traffic is counted since each app started.");
        assert!(says(false, true).starts_with("Energy impact is"));
        assert!(says(true, true).starts_with("Traffic is counted since each app started. Energy impact is"));
        assert_eq!(says(false, false), "");
    }
}

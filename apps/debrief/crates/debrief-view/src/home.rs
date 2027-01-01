//! What Home shows, made ready from the engine's answer: the past in bars, what was done last, what was found, and which plugins have trouble.

use crate::timeline::view::{micros, Span};
use debrief_core::api::{Finding, FindingAction, FindingKind, Severity, WorkspaceSummary};
use debrief_core::home::HomeSummary;
use debrief_core::model::Level;
use debrief_core::plugin::{PluginInfo, PluginStatus};

/// So many of the last actions are shown.
pub const LAST: usize = 8;
/// A time that is shown because of a finding is at least as long as this, in milliseconds.
const AROUND: i64 = 60_000;

/// The time of all events, the last one in it.
fn whole(home: &HomeSummary) -> Option<Span> {
    // conformance: dropped-error — two times that don't fit together have no bars to click on
    home.span().ok().flatten().map(Span::of)
}

/// The time of a bar, in whole milliseconds: what a click on it chooses. None: there is no such bar, or it is so narrow that no event can be in it.
pub fn time_of_bar(home: &HomeSummary, bar: usize) -> Option<Span> {
    let whole = whole(home).filter(|_| home.bucket_ms > 0.0 && bar < home.histogram.len())?;
    let first = home.from? as f64;
    // An event belongs to the bar in which its whole millisecond begins.
    let begins = |n: usize| micros((first + n as f64 * home.bucket_ms).ceil() as i64);
    let last = bar + 1 == home.histogram.len();
    let (from, to) = (begins(bar), if last { whole.to() } else { begins(bar + 1) });
    (from < to).then(|| Span::new(from, to))
}

/// The bar that a time, in microseconds, belongs to. None: it lies outside, or there are no bars.
pub fn bar_of_time(home: &HomeSummary, at: i64) -> Option<usize> {
    let whole = whole(home).filter(|whole| home.bucket_ms > 0.0 && whole.from() <= at && at < whole.to())?;
    // The engine counts an event by its whole millisecond, and the last one stands at the very end of the last bar.
    let bar = (at - whole.from()).div_euclid(1_000) as f64 / home.bucket_ms;
    Some((bar as usize).min(home.histogram.len().checked_sub(1)?))
}

/// Names of what the program notes for itself. Between them nobody would find their own actions.
const NOISE: [&str; 7] = [
    "selection.",
    "search.change",
    "query.change",
    "filter.change",
    "dock.autoHide",
    "dock.pin",
    "timeRange.",
];

/// The last things that somebody did, the newest first. `name` gives the name of the action, such as "file.openFiles".
pub fn last_done<T>(all: &[T], name: impl Fn(&T) -> &str, most: usize) -> Vec<&T> {
    let noise = |name: &str| {
        NOISE.iter().any(|known| {
            if known.ends_with('.') {
                name.starts_with(known)
            } else {
                name == *known
            }
        })
    };
    all.iter().rev().filter(|one| !noise(name(one))).take(most).collect()
}

/// A weight in words. A window never shows it by colour alone.
pub fn weight(severity: Severity) -> &'static str {
    match severity {
        Severity::Critical => "Critical",
        Severity::Warning => "Warning",
        Severity::Info => "Info",
    }
}

/// The findings by weight, the heaviest first and each weight in the engine's order. A weight without findings is left out.
pub fn by_weight(findings: &[Finding]) -> Vec<(Severity, Vec<&Finding>)> {
    let of = |severity| (severity, findings.iter().filter(|f| f.severity == severity).collect::<Vec<_>>());
    let all = [Severity::Critical, Severity::Warning, Severity::Info].map(of);
    all.into_iter().filter(|(_, some)| !some.is_empty()).collect()
}

/// What is wrong with a plugin, in a few words. None: nothing.
pub fn trouble(plugin: &PluginInfo) -> Option<String> {
    let last = |words: String| match &plugin.last_error {
        Some(error) => format!("{words}: {error}"),
        None => words,
    };
    match plugin.status {
        PluginStatus::Quarantined => Some(last("disabled after crashes".into())),
        PluginStatus::Inactive => Some(plugin.inactive_reason.clone().unwrap_or_else(|| "not running".into())),
        _ if plugin.failures == 1 => Some(last("1 contained error".into())),
        _ if plugin.failures > 1 => Some(last(format!("{} contained errors", plugin.failures))),
        _ => plugin.warnings.first().cloned(),
    }
}

/// The numbers at the head of the page that the engine's answer doesn't hold ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Numbers {
    /// Events with the level Error or Fatal.
    pub errors: usize,
    /// Crashes among the findings.
    pub crashes: usize,
}

/// These numbers.
pub fn numbers(summary: &WorkspaceSummary, findings: &[Finding]) -> Numbers {
    let of = |level| summary.levels.get(&level).copied().unwrap_or(0);
    Numbers {
        errors: of(Level::Error) + of(Level::Fatal),
        crashes: findings.iter().filter(|f| f.kind == FindingKind::Crash).count(),
    }
}

/// What a button beside a finding does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Does {
    /// Goes to the time and selects the event.
    Jump,
    /// Shows only the events of that time.
    ShowTime,
    /// Shows the events with that exception.
    ShowException,
    /// Opens the page with all exceptions.
    OpenExceptions,
    /// Opens the window that learns a format from a file.
    SetUpFormat,
    /// Brings the page with this name forward.
    Open(String),
}

impl Does {
    /// What stands on the button.
    pub fn words(&self) -> String {
        match self {
            Self::Jump => "Jump to time".into(),
            Self::ShowTime => "Show these events".into(),
            Self::ShowException => "Show events".into(),
            Self::OpenExceptions => "Open Exceptions".into(),
            Self::SetUpFormat => "Set up format…".into(),
            Self::Open(page) => format!("Open {}", title(page)),
        }
    }
}

/// The title of a page that the engine names. One that isn't known has its own name.
fn title(page: &str) -> String {
    if page == "profile" {
        return "Profile pipeline".into();
    }
    let mut letters = page.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

/// The buttons beside a finding.
pub fn buttons(action: Option<&FindingAction>) -> Vec<Does> {
    match action {
        Some(FindingAction::Zoom { .. }) => vec![Does::Jump, Does::ShowTime],
        Some(FindingAction::Exception { .. }) => vec![Does::ShowException, Does::OpenExceptions],
        Some(FindingAction::SetupFormat { .. }) => vec![Does::SetUpFormat],
        // The engine says "pipeline"; the page is called "profile".
        Some(FindingAction::OpenPanel { panel }) if panel == "pipeline" => vec![Does::Open("profile".into())],
        Some(FindingAction::OpenPanel { panel }) => vec![Does::Open(panel.clone())],
        None => Vec::new(),
    }
}

/// The time to show for a finding between two moments in milliseconds: a quarter more at each side, and a minute and a half at least.
pub fn around(from: i64, to: i64) -> Span {
    let long = to.saturating_sub(from).max(AROUND);
    let middle = from.midpoint(to);
    let half = long / 2 + long / 4;
    let (start, end) = (middle.saturating_sub(half), middle.saturating_add(half));
    Span::new(micros(start.min(from)), micros(end.max(to)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use debrief_core::ports::Coverage;
    use debrief_core::query::Query;

    fn home(from: Option<i64>, bucket_ms: f64, bars: usize) -> HomeSummary {
        HomeSummary {
            sources: 1,
            events: 30,
            errors: 3,
            warnings: 4,
            from,
            to: from.map(|from| from + (bucket_ms * bars as f64) as i64),
            bucket_ms,
            histogram: vec![[0; 6]; bars],
            error_trend: vec![],
            warning_trend: vec![],
            markers: vec![],
            anomaly_count: 0,
            anomalies: vec![],
            exception_groups: 0,
            exception_events: 0,
            analysed: true,
            coverage: Coverage::default(),
        }
    }

    #[test]
    fn a_bar_has_a_time_and_a_time_has_a_bar() {
        let three = home(Some(1_000), 1_000.0, 3);
        let span = |from, to| Some(Span::new(micros(from), micros(to)));
        let bars = [
            (&three, 0, span(1_000, 2_000)),
            // The last event stands at 4,000, and a click on the last bar shows it too.
            (&three, 2, span(3_000, 4_001)),
            (&three, 3, None),
            // Each whole millisecond belongs to the bar in which the engine counts it. Between 1,000.4 and 1,000.8 there is none.
            (&home(Some(1_000), 0.4, 3), 1, None),
            (&home(Some(1_000), 2.5, 3), 0, span(1_000, 1_003)),
            (&home(Some(1_000), 2.5, 3), 1, span(1_003, 1_005)),
            (&home(None, 1_000.0, 3), 0, None),
            (&home(Some(1_000), 0.0, 3), 0, None),
        ];
        for (n, (home, bar, want)) in bars.into_iter().enumerate() {
            assert_eq!(time_of_bar(home, bar), want, "{n}");
        }
        let times = [
            (&three, 999, None),
            (&three, 1_000, Some(0)),
            (&three, 2_500, Some(1)),
            (&three, 4_000, Some(2)),
            (&three, 4_001, None),
            (&home(None, 1_000.0, 3), 5, None),
            (&home(Some(1_000), 0.0, 3), 1_000, None),
            (&home(Some(1_000), 1_000.0, 0), 1_000, None),
        ];
        for (n, (home, at, want)) in times.into_iter().enumerate() {
            assert_eq!(bar_of_time(home, micros(at)), want, "{n}");
        }
        for home in [&three, &home(Some(-7), 2.5, 4), &home(Some(1_000), 0.4, 3)] {
            let mut question = Query::default();
            let (mut next, last) = (home.from.unwrap_or_default(), home.to.unwrap_or_default());
            for (bar, time) in (0..home.histogram.len()).filter_map(|bar| Some((bar, time_of_bar(home, bar)?))) {
                question.during(time.millis());
                assert_eq!(
                    question.from,
                    Some(next),
                    "no event falls between two bars, and none stands in both"
                );
                let to = question.to.unwrap_or_default();
                assert!((next..=to).all(|at| bar_of_time(home, micros(at)) == Some(bar)));
                next = to + 1;
            }
            assert_eq!(next, last + 1, "the last event is in the last bar");
        }
    }

    #[test]
    fn the_last_actions_stand_first_and_the_program_s_own_notes_are_left_out() {
        let all = [
            "file.openFiles",
            "selection.change",
            "timeRange.set",
            "export.run",
            "search.change",
            "search.changeMode",
            "dock.pin",
        ];
        assert_eq!(
            last_done(&all, |name| name, LAST),
            [&"search.changeMode", &"export.run", &"file.openFiles"]
        );
        assert_eq!(last_done(&all, |name| name, 1), [&"search.changeMode"]);
        assert_eq!(last_done(&["a.b"; 20], |name| name, LAST).len(), 8);
    }

    fn finding(severity: Severity, kind: FindingKind) -> Finding {
        Finding {
            kind,
            severity,
            title: String::new(),
            detail: String::new(),
            action: None,
        }
    }

    #[test]
    fn findings_stand_by_weight() {
        use FindingKind::{Crash, Dropped, Exception, FileNotOpened};
        let all = [
            finding(Severity::Info, FileNotOpened),
            finding(Severity::Critical, Crash),
            finding(Severity::Info, Dropped),
        ];
        let told: Vec<_> = by_weight(&all)
            .into_iter()
            .map(|(severity, some)| (weight(severity), some.iter().map(|f| f.kind).collect::<Vec<_>>()))
            .collect();
        assert_eq!(told, [("Critical", vec![Crash]), ("Info", vec![FileNotOpened, Dropped])]);
        assert!(by_weight(&[]).is_empty());
        assert_eq!(weight(finding(Severity::Warning, Exception).severity), "Warning");
    }

    fn plugin(change: impl FnOnce(&mut PluginInfo)) -> PluginInfo {
        let mut plugin = PluginInfo {
            id: "p".into(),
            name: "P".into(),
            version: "1.0.0".into(),
            contributes: vec![],
            status: PluginStatus::Active,
            failures: 0,
            last_error: None,
            requires: vec![],
            provides: vec![],
            inactive_reason: None,
            dependents: vec![],
            warnings: vec![],
            hung: false,
        };
        change(&mut plugin);
        plugin
    }

    #[test]
    fn a_plugin_s_trouble_is_said_in_a_few_words() {
        use PluginStatus::{Disabled, Inactive, Quarantined};
        let cases = [
            (plugin(|_| ()), None),
            (plugin(|p| p.status = Disabled), None),
            (
                plugin(|p| (p.status, p.last_error) = (Quarantined, Some("boom".into()))),
                Some("disabled after crashes: boom"),
            ),
            (plugin(|p| p.status = Quarantined), Some("disabled after crashes")),
            (
                plugin(|p| (p.status, p.inactive_reason) = (Inactive, Some("needs x".into()))),
                Some("needs x"),
            ),
            (plugin(|p| p.status = Inactive), Some("not running")),
            (
                plugin(|p| (p.failures, p.last_error) = (1, Some("oops".into()))),
                Some("1 contained error: oops"),
            ),
            (plugin(|p| p.failures = 2), Some("2 contained errors")),
            (
                plugin(|p| p.warnings = vec!["part missing".into(), "more".into()]),
                Some("part missing"),
            ),
        ];
        for (plugin, want) in cases {
            assert_eq!(trouble(&plugin).as_deref(), want, "{plugin:?}");
        }
    }

    #[test]
    fn a_finding_has_the_buttons_that_fit_it() {
        let words = |action: Option<FindingAction>| buttons(action.as_ref()).iter().map(Does::words).collect::<Vec<_>>();
        let panel = |name: &str| Some(FindingAction::OpenPanel { panel: name.into() });
        let cases = [
            (
                Some(FindingAction::Zoom {
                    from: 1,
                    to: 2,
                    record_id: None,
                }),
                vec!["Jump to time", "Show these events"],
            ),
            (
                Some(FindingAction::Exception {
                    fingerprint: "f".into(),
                    record_id: None,
                }),
                vec!["Show events", "Open Exceptions"],
            ),
            (Some(FindingAction::SetupFormat { path: "/x".into() }), vec!["Set up format…"]),
            (panel("pipeline"), vec!["Open Profile pipeline"]),
            (panel("plugins"), vec!["Open Plugins"]),
            (panel("traces"), vec!["Open Traces"]),
            (None, vec![]),
        ];
        for (action, want) in cases {
            assert_eq!(words(action), want);
        }
        assert_eq!(
            buttons(panel("pipeline").as_ref()),
            [Does::Open("profile".into())],
            "the page's own name"
        );
    }

    #[test]
    fn a_finding_is_shown_with_time_around_it() {
        let shown = |from, to| {
            let span = around(from, to);
            (span.from() / 1_000, span.to() / 1_000)
        };
        assert_eq!(shown(100_000, 100_000), (55_000, 145_000), "a moment: a minute and a half");
        assert_eq!(shown(0, 400_000), (-100_000, 500_000));
        assert_eq!(shown(0, 400_001).1, 500_000, "nothing of the finding is cut off");
    }
}

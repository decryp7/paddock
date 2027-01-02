//! What Home shows, made ready from the engine's answer: the past in bars, what was done last, what was found, and which plugins have trouble.

use crate::number::{counting, Number};
use crate::timeline::view::{micros, Span};
use debrief_core::analysis::AnomalyKind;
use debrief_core::api::{Finding, FindingAction, Severity};
use debrief_core::home::HomeSummary;
use debrief_core::plugin::{PluginInfo, PluginStatus};
use debrief_core::ports::timeline::BarsState;
use debrief_core::ports::Total;

/// So many of the last actions are shown.
pub const LAST: usize = 8;
/// A time that is shown because of a finding is at least as long as this, in milliseconds.
const AROUND: i64 = 60_000;

/// The time of a bar: what a click on it chooses. None: there is no such bar.
pub fn time_of_bar(home: &HomeSummary, bar: usize) -> Option<Span> {
    let history = home.history.as_ref().filter(|history| bar < history.histogram.len())?;
    let begins = |n: usize| {
        let after = i64::try_from(n).ok()?.checked_mul(i64::try_from(history.bucket_ms).ok()?)?;
        Some(micros(history.from.checked_add(after)?))
    };
    let (from, to) = (begins(bar)?, begins(bar + 1)?);
    (from < to).then(|| Span::new(from, to))
}

/// The bar that a time, in microseconds, belongs to. None: it lies outside, or there are no bars.
pub fn bar_of_time(home: &HomeSummary, at: i64) -> Option<usize> {
    let history = home.history.as_ref()?;
    let after = at.checked_sub(micros(history.from))?;
    let bar = after.checked_div_euclid(micros(i64::try_from(history.bucket_ms).ok()?))?;
    usize::try_from(bar).ok().filter(|bar| *bar < history.histogram.len())
}

/// What has to stand beside the bars, or in their place. None: there are bars, and their numbers are right.
pub fn about_bars(home: &HomeSummary) -> Option<String> {
    let Some(history) = &home.history else {
        return Some("No event has a time.".into());
    };
    match &history.state {
        BarsState::Exact | BarsState::Coarser(_) => None,
        BarsState::Counting { looked, of } => Some(format!("{}. The bars can grow.", counting(*looked, *of))),
        BarsState::NoSuchLane => Some("The number of events over time isn't known.".into()),
        BarsState::NotKnown(why) => Some(format!("The number of events over time isn't known: {why}")),
    }
}

/// What has to stand beside the marks of the history. None: all of them are there, or there is no history.
pub fn about_marks(home: &HomeSummary) -> Option<&'static str> {
    let (_, missing) = home.history.as_ref()?.markers.parts();
    (!missing.is_empty()).then_some("There are more marks than are shown.")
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

/// The numbers at the head of the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Numbers {
    /// All events.
    pub events: Number,
    /// Events with the level Error or Fatal.
    pub errors: Number,
    /// Events with the level Warning.
    pub warnings: Number,
    /// Programs that surely crashed.
    pub crashes: Number,
    /// Programs that perhaps crashed: nothing came after a fatal event or an exception.
    pub possible_crashes: Number,
    /// Anomalies of every kind.
    pub anomalies: Number,
    /// Kinds of exceptions.
    pub exception_groups: Number,
    /// Events with an exception.
    pub exception_events: Number,
}

/// These numbers.
pub fn numbers(home: &HomeSummary) -> Numbers {
    // The engine counts over everything that it found, not only over what the lists on the page hold. It doesn't know a number only when the
    // analyses didn't run.
    let found = |total| match total {
        Total::Unknown => Number::not_looked(),
        total => total.into(),
    };
    Numbers {
        events: Number::exact(home.events as u64),
        errors: Number::exact(home.errors as u64),
        warnings: Number::exact(home.warnings as u64),
        crashes: found(home.found_of(AnomalyKind::Crash)),
        possible_crashes: found(home.found_of(AnomalyKind::PossibleCrash)),
        anomalies: found(home.found_anomalies()),
        exception_groups: found(home.found_exception_groups()),
        exception_events: found(home.found_exception_events()),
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
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;
    use debrief_core::api::FindingKind;
    use debrief_core::home::HomeHistory;
    use debrief_core::limits::{FieldPath, EVENTS};
    use debrief_core::ports::timeline::Step;
    use debrief_core::ports::{Bounded, Cut};
    use debrief_core::time_span::TimeSpan;
    use gpui::number::Region;

    fn home(from: i64, bucket_ms: u64, bars: usize) -> HomeSummary {
        HomeSummary {
            sources: 1,
            events: 30,
            errors: 3,
            warnings: 4,
            // The first event comes after the beginning of the first bar.
            from: Some(from + 1),
            to: Some(from.saturating_add(bucket_ms as i64 * bars as i64) - 1),
            history: Some(HomeHistory {
                state: BarsState::Exact,
                from,
                bucket_ms,
                histogram: vec![[0; 6]; bars],
                error_trend: vec![],
                warning_trend: vec![],
                markers: Bounded::complete(vec![]),
            }),
            anomaly_count: 0,
            anomaly_kinds: Default::default(),
            anomalies: vec![],
            exception_groups: 0,
            exception_events: 0,
            analysed: true,
            anomalies_left_out: vec![],
            exceptions_left_out: vec![],
        }
    }

    #[test]
    fn a_bar_has_a_time_and_a_time_has_a_bar() {
        let three = home(1_000, 1_000, 3);
        let span = |from, to| Some(Span::new(micros(from), micros(to)));
        let none = HomeSummary {
            history: None,
            ..three.clone()
        };
        let bars = [
            (&three, 0, span(1_000, 2_000)),
            (&three, 2, span(3_000, 4_000)),
            (&three, 3, None),
            (&none, 0, None),
            (&home(1_000, 0, 3), 0, None),
            // A damaged time at the very end of what a number can hold.
            (&home(i64::MAX - 10, 5_000, 1), 0, None),
        ];
        for (n, (home, bar, want)) in bars.into_iter().enumerate() {
            assert_eq!(time_of_bar(home, bar), want, "{n}");
        }
        let times = [
            (&three, 999, None),
            (&three, 1_000, Some(0)),
            (&three, 2_500, Some(1)),
            (&three, 3_999, Some(2)),
            (&three, 4_000, None),
            (&none, 1_000, None),
            (&home(1_000, 0, 3), 1_000, None),
            (&home(1_000, 1_000, 0), 1_000, None),
        ];
        for (n, (home, at, want)) in times.into_iter().enumerate() {
            assert_eq!(bar_of_time(home, micros(at)), want, "{n}");
        }
        for home in [&three, &home(-7, 2, 4)] {
            let mut next = home.history.as_ref().unwrap().from;
            for bar in 0..home.history.as_ref().unwrap().histogram.len() {
                let time = time_of_bar(home, bar).unwrap();
                let asked = time.millis();
                assert_eq!(asked.from(), next, "no event falls between two bars, and none stands in both");
                assert!((asked.from()..=asked.last()).all(|at| bar_of_time(home, micros(at)) == Some(bar)));
                next = asked.until().unwrap();
            }
        }
    }

    #[test]
    fn bars_that_are_not_right_are_never_shown_without_a_word() {
        let said = |state| {
            let mut home = home(1_000, 1_000, 3);
            home.history.as_mut().unwrap().state = state;
            about_bars(&home)
        };
        let counting = |looked, of| said(BarsState::Counting { looked, of }).unwrap();
        assert_eq!(said(BarsState::Exact), None);
        assert_eq!(said(BarsState::Coarser(Step::ALL[9])), None, "fewer bars, and each is right");
        assert!(counting(1, 4).contains("25 %"));
        assert!(counting(1_000, 1_000).contains("99 %"), "it isn't over");
        let timeless = HomeSummary {
            history: None,
            ..home(1_000, 1_000, 3)
        };
        assert_eq!(about_bars(&timeless).as_deref(), Some("No event has a time."));
        assert!(said(BarsState::NotKnown("the file is locked".into()))
            .unwrap()
            .ends_with("the file is locked"));
        assert!(said(BarsState::NoSuchLane).unwrap().contains("isn't known"));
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

    /// What makes a case out of an answer.
    type Change = fn(&mut HomeSummary);

    /// Says that something is missing.
    fn cut() -> Cut {
        Cut::counted_first(&EVENTS, FieldPath::lit("events"), 1, 2, 0).unwrap()
    }

    #[test]
    fn the_head_never_shows_a_plain_number_for_what_is_not_known() {
        let region = Region::new("en-GB").unwrap();
        // Two crashes and 200 slow moments, in four groups of seven exceptions.
        let told = |change: Change| {
            let mut home = HomeSummary {
                anomaly_count: 202,
                anomaly_kinds: [(AnomalyKind::Crash, 2), (AnomalyKind::SlowOutlier, 200)].into(),
                exception_groups: 4,
                exception_events: 7,
                ..home(1_000, 1_000, 3)
            };
            change(&mut home);
            let all = numbers(&home);
            let found = [&all.crashes, &all.possible_crashes, &all.anomalies];
            let thrown = [&all.exception_groups, &all.exception_events];
            assert_eq!([all.events, all.errors, all.warnings], [30, 3, 4].map(Number::exact));
            (
                found.map(|n| n.words(&region)).join(", "),
                thrown.map(|n| n.words(&region)).join(", "),
            )
        };
        let (found, thrown) = ("2, 0, 202", "4, 7");
        let partly = "at least 2, not known: not all were counted, at least 202";
        let cases: [(_, Change, _, _); 4] = [
            ("nothing was left out", |_| (), found, thrown),
            (
                "the anomalies were cut",
                |home| home.anomalies_left_out = vec![cut()],
                partly,
                thrown,
            ),
            (
                "the exceptions were cut",
                |home| home.exceptions_left_out = vec![cut()],
                found,
                "at least 4, at least 7",
            ),
            (
                "the analyses were not asked",
                |home| home.analysed = false,
                "not looked yet, not looked yet, not looked yet",
                "not looked yet, not looked yet",
            ),
        ];
        for (name, change, found, thrown) in cases {
            assert_eq!(told(change), (found.to_owned(), thrown.to_owned()), "{name}");
        }
    }

    #[test]
    fn marks_that_are_missing_are_named_and_a_cut_of_the_analyses_is_not_one_of_them() {
        let mut home = home(1_000, 1_000, 3);
        (home.anomalies_left_out, home.exceptions_left_out) = (vec![cut()], vec![cut()]);
        assert_eq!(about_marks(&home), None);
        home.history.as_mut().unwrap().markers = Bounded::with(vec![], Some(cut()));
        assert!(about_marks(&home).unwrap().contains("more marks"));
        home.history = None;
        assert_eq!(about_marks(&home), None, "about_bars says that there is no history");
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
                    span: TimeSpan::holding(1, 2),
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

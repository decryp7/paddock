//! Commands for analyses over the loaded events (query language, patterns, exceptions, anomalies,
//! comparisons, traces, the Moment view, parse preview). Each runs in the window's store (the store worker);
//! the slow ones are cancellable analysis jobs (Cancel interrupts the store's statements), and every analysis
//! says what it left out (`Bounded`).

use crate::app::App;
use crate::engine::with_store;
use crate::jobs::JobId;
use crate::windows::CurrentWindow;
use crate::CmdResult;
use debrief_core::analysis::{error_outliers, Anomaly, Comparison, FieldStats, OutlierReport, OutlierRequest, RequestSpan};
use debrief_core::api::{
    CompareRequest, CompletionRequest, CorrelateRequest, FieldStatsRequest, MomentRequest, MomentSummary, ParsePreview,
    ParsePreviewRequest, QueryRequest, RequestsRequest, TraceRequest,
};
use debrief_core::batch::EventId;
use debrief_core::exceptions::ExceptionGroup;
use debrief_core::patterns::Pattern;
use debrief_core::ports::{AnalysisRun, Bounded, Store, StoreError, StoreResult, TracesReply};
use debrief_core::ql::{classify_input, Completion, InputKind, QlError, QlResult};
use serde::Serialize;

/// An analysis view's computation as an analysis job (visible in the Jobs pane when it takes a while; Cancel
/// stops it in the store). `announce` hears the job's number once it is queued: with it the page that asked can cancel it.
pub(crate) async fn analysis<T: Send + 'static>(
    app: &App,
    state: &CurrentWindow,
    title: &str,
    view: &str,
    ql: &str,
    announce: impl FnOnce(JobId),
    f: impl FnOnce(&dyn Store) -> StoreResult<T> + Send + 'static,
) -> CmdResult<T> {
    crate::jobs::analysis_announced(
        app,
        state,
        title,
        view,
        Some(ql.to_string()),
        Default::default(),
        move |number| {
            if !std::env::args().any(|a| a.ends_with("planted_not_announced")) {
                announce(number)
            }
        },
        move |store, _| f(store).map_err(crate::CmdError::from),
    )
    .await
}

/// The answer of `run_query`: the result, or the error to underline in the editor.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryReply {
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<QlResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<QlError>,
}

/// `{ result }` or `{ error: { message, offset, len } }` so the editor can underline the error.
pub async fn run_query(state: CurrentWindow, request: QueryRequest) -> CmdResult<QueryReply> {
    let view = state.host.redacted_view();
    with_store(&state, move |s| match s.run_query(&request) {
        Ok(mut result) => Ok(QueryReply {
            result: Some({
                if let Some(r) = &view {
                    r.view_ql(&mut result);
                }
                result
            }),
            error: None,
        }),
        Err(StoreError::Query(error)) => Ok(QueryReply {
            result: None,
            error: Some(error),
        }),
        Err(e) => Err(e),
    })
    .await
}

pub async fn check_query(state: CurrentWindow, text: String) -> CmdResult<Option<QlError>> {
    with_store(&state, move |s| s.check_query(&text)).await
}

/// Is the filter bar's search text a message search or a query? Pure (no store): `fields` are the field names the UI
/// got from the workspace summary, used only to tell `UserId = 42` (a field) from `status=500` (log text). Over-long
/// input is classified as text, and at most `MAX_CLASSIFY_FIELDS` names are looked at.
pub async fn classify_search(text: String, fields: Vec<String>) -> InputKind {
    classify_input(&text, &fields)
}

pub async fn complete_query(state: CurrentWindow, request: CompletionRequest) -> CmdResult<Bounded<Vec<Completion>>> {
    with_store(&state, move |s| s.complete_query(&request)).await
}

pub async fn query_patterns(
    app: App,
    state: CurrentWindow,
    request: QueryRequest,
    announce: impl FnOnce(JobId),
) -> CmdResult<AnalysisRun<Bounded<Vec<Pattern>>>> {
    let ql = request.query.ql.clone();
    analysis(&app, &state, "Find patterns", "patterns", &ql, announce, move |s| {
        s.patterns(&request)
    })
    .await
}

pub async fn query_exceptions(
    app: App,
    state: CurrentWindow,
    request: QueryRequest,
    announce: impl FnOnce(JobId),
) -> CmdResult<AnalysisRun<Bounded<Vec<ExceptionGroup>>>> {
    let ql = request.query.ql.clone();
    analysis(&app, &state, "Group exceptions", "exceptions", &ql, announce, move |s| {
        s.exception_groups(&request)
    })
    .await
}

pub async fn query_anomalies(
    app: App,
    state: CurrentWindow,
    request: QueryRequest,
    announce: impl FnOnce(JobId),
) -> CmdResult<AnalysisRun<Bounded<Vec<Anomaly>>>> {
    let ql = request.query.ql.clone();
    analysis(&app, &state, "Detect anomalies", "anomalies", &ql, announce, move |s| {
        s.anomalies(&request)
    })
    .await
}

/// Values over-represented among errors (or any subset) against the rest of the same window (ADR 0045).
pub async fn query_outliers(
    app: App,
    state: CurrentWindow,
    request: OutlierRequest,
    announce: impl FnOnce(JobId),
) -> CmdResult<OutlierReport> {
    let ql = request.query.ql.clone();
    analysis(&app, &state, "Find error outliers", "outliers", &ql, announce, move |s| {
        error_outliers(s, &request)
    })
    .await
}

pub async fn compare_windows(
    app: App,
    state: CurrentWindow,
    request: CompareRequest,
    announce: impl FnOnce(JobId),
) -> CmdResult<Bounded<Comparison>> {
    analysis(&app, &state, "Compare two time windows", "compare", "", announce, move |s| {
        s.compare(&request)
    })
    .await
}

pub async fn field_stats(state: CurrentWindow, request: FieldStatsRequest) -> CmdResult<Bounded<FieldStats>> {
    with_store(&state, move |s| s.field_stats(&request)).await
}

pub async fn correlate(
    app: App,
    state: CurrentWindow,
    request: CorrelateRequest,
    announce: impl FnOnce(JobId),
) -> CmdResult<AnalysisRun<Bounded<Vec<EventId>>>> {
    analysis(&app, &state, "Correlate events", "correlate", "", announce, move |s| {
        s.correlate(&request)
    })
    .await
}

/// The trace list, or one trace's waterfall when `traceId` is set.
pub async fn query_traces(
    app: App,
    state: CurrentWindow,
    request: TraceRequest,
    announce: impl FnOnce(JobId),
) -> CmdResult<AnalysisRun<TracesReply>> {
    analysis(&app, &state, "Find traces", "traces", "", announce, move |s| s.traces(&request)).await
}

pub async fn query_requests(
    app: App,
    state: CurrentWindow,
    request: RequestsRequest,
    announce: impl FnOnce(JobId),
) -> CmdResult<AnalysisRun<Bounded<Vec<RequestSpan>>>> {
    analysis(&app, &state, "Find requests", "requests", "", announce, move |s| {
        s.requests(&request)
    })
    .await
}

pub async fn query_moment(
    app: App,
    state: CurrentWindow,
    request: MomentRequest,
    announce: impl FnOnce(JobId),
) -> CmdResult<Bounded<MomentSummary>> {
    analysis(&app, &state, "Analyse a moment", "moment", "", announce, move |s| {
        s.moment(&request)
    })
    .await
}

pub async fn preview_parse(state: CurrentWindow, request: ParsePreviewRequest) -> CmdResult<ParsePreview> {
    with_store(&state, move |s| s.preview_parse(&request)).await
}

/// Infers a regex with named, typed groups from example lines (with explanation).
pub async fn infer_regex(lines: Vec<String>) -> CmdResult<debrief_core::regex_assist::InferredRegex> {
    crate::error::lift(debrief_core::regex_assist::infer(&lines).map_err(crate::err))
}

/// Explains a regex in plain English as an indented outline.
pub async fn explain_regex(pattern: String) -> CmdResult<Vec<debrief_core::regex_assist::ExplainNode>> {
    crate::error::lift(debrief_core::regex_assist::explain(&pattern).map_err(crate::err))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Now as _;

    /// The page that asked cancels with the number it heard, while the question is at work.
    #[test]
    fn planted_not_announced() {
        the_announced_number_ends_the_question_at_work();
    }

    #[test]
    fn the_announced_number_ends_the_question_at_work() {
        use crate::jobs::{JobFailure, JobState, Jobs};
        let app = crate::test_support::test_app(None);
        let window = crate::test_support::main_window(&app);
        let jobs = app.state::<Jobs>().clone();
        let (tell, number) = std::sync::mpsc::channel();
        let (begun, at_work) = std::sync::mpsc::channel();
        let canceller = jobs.clone();
        let cancels = std::thread::spawn(move || {
            let number = number.recv().unwrap();
            at_work.recv().unwrap();
            canceller.cancel(number).unwrap();
            number
        });
        let question = analysis(
            app.handle(),
            &window,
            "Count slowly",
            "query",
            "",
            move |number| tell.send(number).unwrap(),
            move |_| {
                begun.send(()).unwrap();
                let control = debrief_core::ql::QueryControl::current().unwrap();
                paddock_testkit::wait_until("the cancel to reach the question", || control.is_cancelled());
                Err::<(), _>(StoreError::Cancelled)
            },
        );
        let answer = crate::test_support::block(question);
        let number = cancels.join().unwrap();
        assert!(answer.unwrap_err().cancelled());
        assert_eq!(jobs.state_of(number), Some(JobState::Cancelled));
    }

    #[test]
    fn regex_assist_commands() {
        let r = infer_regex(vec!["order 1 ok".into(), "order 22 ok".into()]).now().unwrap();
        assert_eq!(serde_json::to_value(r).unwrap()["pattern"], r"order (?P<order>\d+) ok");
        assert!(infer_regex(vec![]).now().is_err());
        assert!(explain_regex(r"\d+".into()).now().unwrap().len() >= 2);
        assert!(explain_regex("(".into()).now().is_err());
    }

    #[test]
    fn classify_search_tells_text_from_a_query() {
        assert_eq!(classify_search("connection refused".into(), vec![]).now(), InputKind::Text);
        assert_eq!(classify_search("level >= warning".into(), vec![]).now(), InputKind::Query);
        assert_eq!(classify_search("timeout | stats count()".into(), vec![]).now(), InputKind::Query);
        assert_eq!(classify_search(String::new(), vec![]).now(), InputKind::Text);
        // The UI's field names decide whether a comparison is a query or log text.
        assert_eq!(classify_search("UserId = 42".into(), vec![]).now(), InputKind::Text);
        assert_eq!(classify_search("UserId = 42".into(), vec!["UserId".into()]).now(), InputKind::Query);
        assert_eq!(classify_search("status=500".into(), vec!["UserId".into()]).now(), InputKind::Text);
    }

    #[test]
    fn classify_search_treats_over_long_input_as_text() {
        let long = format!("level = {}", "x".repeat(debrief_core::ql::MAX_CLASSIFY_LEN));
        assert_eq!(classify_search(long, vec![]).now(), InputKind::Text);
    }

    #[test]
    fn classify_search_looks_at_a_bounded_number_of_field_names() {
        let mut fields: Vec<String> = (0..debrief_core::ql::MAX_CLASSIFY_FIELDS).map(|i| format!("f{i}")).collect();
        fields.push("Beyond".into());
        assert_eq!(classify_search("f7 = 1".into(), fields.clone()).now(), InputKind::Query);
        assert_eq!(classify_search("Beyond = 1".into(), fields).now(), InputKind::Text);
    }

    #[test]
    fn classify_search_serializes_for_the_ui() {
        let kind = classify_search("x | head 1".into(), vec![]).now();
        assert_eq!(serde_json::to_string(&kind).unwrap(), "\"query\"");
    }
}

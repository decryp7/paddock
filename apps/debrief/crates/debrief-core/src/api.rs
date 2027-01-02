//! Request and response types of the store API. Their serde names are the wire
//! format the UI depends on.

use crate::batch::EventId;
use crate::chart::ChartDef;
use crate::limits::{found, highest, CONTEXT_LINES, COUNTED_VALUES};
use crate::model::Level;
use crate::query::Query;
use crate::time_span::TimeSpan;
use paddock_limits::{Bounded, Cut, CutRow, FieldPath, First, Selection, Total};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceInfo {
    pub id: u32,
    pub path: String,
    pub name: String,
    /// Logical log the file belongs to: rolled, dated and rotated files of one
    /// log share it (`logs/app.log` for `logs/app.log.1`), so the UI can collapse them.
    pub group: String,
    pub importer: String,
    pub records: usize,
    pub skipped: usize,
    /// Events cut because they grew past the importer's event limit (the rest continues in a new
    /// event carrying [`crate::importers::text::CONTINUED_FIELD`]).
    pub split_events: usize,
    /// Events removed by the profile's pipeline.
    pub dropped: usize,
    /// Events in/out of each pipeline step for this file.
    #[serde(skip)]
    pub step_stats: Vec<crate::pipeline::StepStats>,
    pub error: Option<String>,
    pub from: Option<i64>,
    pub to: Option<i64>,
    /// Clock-skew correction applied to this source's timestamps (ms; 0 = none).
    pub offset_ms: i64,
    /// How the source is stored on disk, which decides how it can be opened outside Debrief.
    pub file_kind: FileKind,
    /// Many events without a readable timestamp (see [`crate::timestamp_issue`]).
    pub timestamp_issue: Option<TimestampIssue>,
    /// Display name of the file this logical source was split from by a `[[route]]` (ADR 0020); `None` for a
    /// file's own source. Logical sources of one file share its `path`.
    #[serde(default)]
    pub routed_from: Option<String>,
    /// Import problems of this source, one entry per kind (e.g. lines that look like events but match no
    /// format).
    #[serde(default)]
    pub problems: Vec<crate::ingest::Problem>,
    /// Fields the source's importer and parser declare as identifying who wrote an event (instance-key
    /// candidates).
    #[serde(skip)]
    pub identity: Vec<String>,
    /// Id of the parser that read the source (ADR 0026).
    #[serde(default)]
    pub parser: Option<String>,
    /// How the source's text was decoded and how sure that is (`None` for binary formats and sources read
    /// before encodings were recorded).
    #[serde(default)]
    pub encoding: Option<crate::ingest::EncodingInfo>,
}

/// How a source is stored on disk: what "Open file", "Open at line" and "Show in folder" can do with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileKind {
    /// A plain text file: event line numbers are lines of the file.
    #[default]
    Text,
    /// A file read by a binary importer (event log, trace...): its line numbers are record numbers.
    Binary,
    /// A gzip file: line numbers refer to the decompressed text.
    Compressed,
    /// A member of a zip archive: there is no file of its own to open.
    ArchiveMember,
}

/// A source whose timestamps could not be read for many of its events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimestampIssue {
    /// Events (lines that start an event) without a readable timestamp.
    pub unparsed_lines: usize,
    /// All events of the source.
    pub total_lines: usize,
    /// Up to three such lines, each cut to a bounded length.
    pub examples: Vec<String>,
    /// The 1-based line number of each example (same order), for jumping to it.
    pub example_lines: Vec<u32>,
    /// A timestamp format the engine checked against those lines, if one reads them.
    pub suggestion: Option<TimestampSuggestion>,
}

/// A timestamp format proposed for a parser's `[format] timestamp_formats`, verified to parse the sample lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimestampSuggestion {
    /// strftime format, e.g. `%a %b %d %H:%M:%S %Y`.
    pub format: String,
    /// The timestamp text of the first sample, as the format reads it.
    pub sample: String,
    /// The parser lines (`[format]`) that add the format, merged over the source's parser.
    pub parser_snippet: String,
    /// Sample lines (without a readable timestamp) the format reads.
    pub parsed_samples: usize,
    /// Sample lines the format was checked against.
    pub checked_samples: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnrecognizedFile {
    pub path: String,
    pub name: String,
    pub reason: String,
    /// Its importer crashed (contained): a bug to report, not an unknown format.
    #[serde(default)]
    pub crashed: bool,
    /// The limit that stopped its importer ([`crate::limits::REGISTRY`] knows the setting that raises it).
    #[serde(default)]
    pub limit: Option<paddock_limits::LimitExceeded>,
    /// A folder that could not be listed, or a file that could not be looked at or read: nobody knows what it holds, and the next import
    /// looks again.
    #[serde(default)]
    pub unlisted: bool,
    /// Links whose targets were not read: 1 for a link, more for a folder with many of them, else 0. Trying again changes nothing.
    #[serde(default)]
    pub links: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldInfo {
    pub name: String,
    pub count: usize,
    pub distinct: usize,
    pub numeric: bool,
    pub derived: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkerKind {
    pub kind: String,
    /// Who defines it: `profile`, `builtin` or a plugin id.
    pub owner: String,
    /// Lifecycle meaning of a plugin kind: start, stop or crash.
    pub role: Option<crate::plugin::markers::MarkerRole>,
    pub label: String,
    pub lifecycle: bool,
    pub color: Option<String>,
    /// One of `profile::MARKER_ICONS` or a custom icon name; none = built-in shape.
    pub icon: Option<String>,
    /// Generated badge text (1–3 chars); takes precedence over `icon`.
    pub badge: Option<String>,
    /// Badge outline: circle, square, diamond or hexagon.
    pub shape: Option<String>,
    /// Meaning of the marker, for the legend and tooltips.
    pub description: Option<String>,
    /// The default rule of a plugin kind (all conditions must match), shown
    /// read-only. Empty for profile and built-in kinds (their rules are in
    /// the profile) and for kinds a plugin only marks programmatically.
    pub when: Vec<crate::condition::ConditionCfg>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSummary {
    pub sources: Vec<SourceInfo>,
    pub unrecognized: Vec<UnrecognizedFile>,
    pub total: usize,
    /// Events without a timestamp: in the grid (marked), not on the timeline or in time filters.
    pub untimed: usize,
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub levels: BTreeMap<Level, usize>,
    pub fields: Bounded<Vec<FieldInfo>>,
    pub default_group_by: Vec<String>,
    pub marker_kinds: Vec<MarkerKind>,
    pub charts: Vec<ChartDef>,
    pub profile_name: String,
    pub load_ms: u64,
    /// Events removed by the profile's pipeline, across all sources.
    pub dropped: usize,
    /// Custom marker icons from the profile (sanitised), by name.
    pub icons: Vec<crate::icons::CustomIcon>,
    /// Events in/out of each `[[pipeline]]` step, summed over all sources.
    pub pipeline: Vec<PipelineStepInfo>,
    pub plugins: Vec<crate::plugin::PluginInfo>,
    pub exporters: Vec<ExporterInfo>,
    /// The profile's dashboards.
    pub dashboards: Vec<crate::dashboard::DashboardCfg>,
    /// The profile's lenses (named view presets).
    pub lenses: Vec<crate::lens::LensCfg>,
    /// Pages, facets and source context are redacted (the "Redacted view").
    pub redacted_view: bool,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextRequest {
    pub record_id: EventId,
    #[serde(default = "default_radius")]
    pub before: usize,
    #[serde(default = "default_radius")]
    pub after: usize,
}

fn default_radius() -> usize {
    10
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq, serde::Deserialize)]
pub struct SourceLine {
    pub line: u32,
    pub text: String,
}

/// Most characters of a line that are shown.
const MAX_LINE_CHARS: usize = 10_000;

impl SourceLine {
    /// Line number `line` of a file; a cut text ends with an ellipsis.
    pub fn new(line: u32, text: &str) -> SourceLine {
        let text = text.trim_end_matches('\r');
        let text = match text.char_indices().nth(MAX_LINE_CHARS) {
            Some((at, _)) => format!("{}…", &text[..at]),
            None => text.to_string(),
        };
        SourceLine { line, text }
    }
}

/// The lines around an event; `lacking`: there are more of those that were asked for, or nobody knows.
pub fn context_lines(lines: Vec<SourceLine>, lacking: bool) -> Bounded<Vec<SourceLine>> {
    let shown = lines.len() as u64;
    let cut = || Cut::maybe(&CONTEXT_LINES, FieldPath::lit("lines"), shown, Selection::First { from: 0 });
    Bounded::with(lines, lacking.then(cut))
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceContext {
    pub source_name: String,
    /// Line of the event itself.
    pub line: u32,
    /// The lines around it. It says so when lines that were asked for can be missing.
    pub lines: Bounded<Vec<SourceLine>>,
    /// Why the lines are not read from the file (e.g. it is missing, so the stored events are shown).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryRequest {
    #[serde(default)]
    pub query: Query,
}

/// Where to look for the ends of programs ([`crate::ports::Analysis::last_words`]): many logs in one question.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LastWordsRequest {
    /// A file belongs to one of them at most.
    pub logs: Vec<LogLook>,
}

/// Which lines of one log to read. Each log is looked at by itself: the times of two logs say nothing of each other.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LogLook {
    pub span: TimeSpan,
    /// The files of the log. None: nothing is read.
    pub sources: Vec<u32>,
    /// Only the lines of these instances. Empty: of all.
    pub instances: Vec<String>,
}

impl LastWordsRequest {
    /// Refuses a file that stands in two logs: an end in it would be told twice.
    pub fn check(&self) -> Result<(), String> {
        let mut seen = std::collections::HashSet::new();
        match self.logs.iter().flat_map(|log| &log.sources).find(|id| !seen.insert(**id)) {
            Some(twice) => Err(format!("the file {twice} stands twice in the logs to look at")),
            None => Ok(()),
        }
    }
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompletionRequest {
    pub text: String,
    pub cursor: usize,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareRequest {
    pub a: Query,
    pub b: Query,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldStatsRequest {
    #[serde(default)]
    pub query: Query,
    pub field: String,
    #[serde(default = "default_histogram")]
    pub buckets: usize,
}

fn default_histogram() -> usize {
    20
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CorrelateRequest {
    pub field: String,
    pub value: String,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceRequest {
    #[serde(default)]
    pub query: Query,
    /// Empty: list traces. Set: the waterfall of that trace.
    #[serde(default)]
    pub trace_id: String,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceSummary {
    pub trace_id: String,
    pub spans: usize,
    pub errors: u32,
    pub start: i64,
    pub duration_ms: f64,
    pub root: String,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestsRequest {
    #[serde(default)]
    pub query: Query,
    /// Field(s) identifying a request, `A|B` for alternatives.
    #[serde(default = "default_request_field")]
    pub id_field: String,
}

fn default_request_field() -> String {
    "RequestId|CorrelationId|TraceId".into()
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MomentRequest {
    /// Structural filters (instances, fields) applied to every section; of its time `span` takes the place, also of a live window.
    #[serde(default)]
    pub query: Query,
    pub span: TimeSpan,
}

/// How much of a query's matching records the analyses look at: at most a fixed number (the first in
/// time order), so a huge selection stays responsive. `analysed < total` means the results are partial.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub struct AnalysisCoverage {
    pub analysed: u64,
    pub total: u64,
}

impl AnalysisCoverage {
    /// Coverage of `total` matching records under the limit `max`.
    pub fn of(total: u64, max: u64) -> AnalysisCoverage {
        AnalysisCoverage {
            analysed: total.min(max),
            total,
        }
    }

    pub fn is_complete(&self) -> bool {
        self.analysed >= self.total
    }

    /// What the answer `of` these events says about it: `None` when all were looked at.
    pub fn cut(&self, row: &CutRow<First>, of: FieldPath) -> Option<Cut> {
        Cut::counted_first(row, of, self.analysed, self.total, 0)
    }
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MomentSummary {
    pub span: TimeSpan,
    pub total: usize,
    pub levels: BTreeMap<Level, usize>,
    pub instances: Bounded<Vec<MomentInstance>>,
    pub metrics: Bounded<Vec<MetricWindow>>,
    /// Most active users, each with the field it was read from so the UI can filter by `field = value`.
    pub users: Bounded<Vec<UserCount>>,
    pub activity: Bounded<Vec<ActivityItem>>,
    pub anomalies: Bounded<Vec<crate::analysis::Anomaly>>,
}

/// How many events in a moment came from one user, and the field that named them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserCount {
    /// The `activity.user` field the value was read from (the first one present on the event).
    pub field: String,
    pub value: String,
    pub count: u64,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MomentInstance {
    pub key: String,
    pub events: usize,
    pub warnings: usize,
    pub errors: usize,
    pub patterns: Bounded<Vec<crate::patterns::Pattern>>,
    /// First error or fatal event in the window.
    pub first_error: Option<EventId>,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricWindow {
    /// Instance key, or machine · process for PerfMon counters.
    pub series: String,
    /// Field name, or the PerfMon counter.
    pub metric: String,
    pub samples: usize,
    pub min: f64,
    pub avg: f64,
    pub max: f64,
    pub last: f64,
    /// Average over the window of the same length just before.
    pub previous_avg: Option<f64>,
    pub change_pct: Option<f64>,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityItem {
    pub id: EventId,
    pub ts: i64,
    pub instance: String,
    pub user: Option<String>,
    pub action: String,
    pub level: Level,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsePreviewRequest {
    /// Candidate parser TOML (may be unsaved); empty: the parser the library chooses for the sample.
    pub toml: String,
    /// Candidate profile TOML (may be unsaved); empty: the active profile.
    #[serde(default)]
    pub profile: String,
    /// Sample content, e.g. the first lines of a file.
    pub sample: String,
    /// File name, for importers that look at it.
    #[serde(default)]
    pub file_name: String,
    #[serde(default = "default_preview_records")]
    pub limit: usize,
}

fn default_preview_records() -> usize {
    50
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedPreview {
    pub line: u32,
    pub ts: Option<i64>,
    pub level: Level,
    pub message: String,
    pub exception: Option<String>,
    pub fields: Map<String, Value>,
    pub markers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsePreview {
    pub importer: Option<String>,
    /// Id of the parser that read the sample (ADR 0026).
    #[serde(default)]
    pub parser: Option<String>,
    pub records: Bounded<Vec<ParsedPreview>>,
    pub total: usize,
    pub skipped: usize,
    pub dropped: usize,
    /// Why the sample could not be read; the other fields say nothing then.
    pub error: Option<String>,
}

impl ParsePreview {
    /// The sample could not be read.
    pub fn failed(error: String) -> ParsePreview {
        ParsePreview {
            importer: None,
            parser: None,
            records: Bounded::complete(Vec::new()),
            total: 0,
            skipped: 0,
            dropped: 0,
            error: Some(error),
        }
    }
}

/// How urgent a finding of the health check is (shared with import problems, `debrief_plugin_api::problems`).
pub use debrief_plugin_api::problems::Severity;

/// What the UI should do when the user follows a finding.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum FindingAction {
    /// Zoom to a time range and select an event.
    Zoom { span: TimeSpan, record_id: Option<EventId> },
    /// Show the events of an exception group.
    Exception { fingerprint: String, record_id: Option<EventId> },
    /// Open the format wizard for a file.
    SetupFormat { path: String },
    /// Open a panel (e.g. "plugins", "pipeline").
    OpenPanel { panel: String },
}

/// What a finding of the health check is about (the UI picks an icon and counts crashes by it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FindingKind {
    Crash,
    /// Nothing came after a fatal event or an exception; whether the program still runs isn't known.
    PossibleCrash,
    ErrorSpike,
    MemoryGrowth,
    Silence,
    SlowOutlier,
    RateChange,
    Exception,
    UnreadLines,
    NoTimestamps,
    FileNotOpened,
    Dropped,
    PluginQuarantined,
    /// Findings left out because there were too many to list.
    NotShown,
}

/// One line of the automatic health check, in plain English.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub kind: FindingKind,
    pub severity: Severity,
    pub title: String,
    pub detail: String,
    pub action: Option<FindingAction>,
}

/// Opened paths, removed files and clock offsets, enough to rebuild the workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WorkspaceState {
    pub roots: Vec<String>,
    pub removed: Vec<String>,
    /// Clock-skew offsets by source path.
    pub offsets: crate::skew::ClockOffsets,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PipelineStepInfo {
    pub index: usize,
    pub step: String,
    pub input: usize,
    pub output: usize,
    /// Records the step failed on and left unchanged (`script` runtime errors and limits).
    pub errors: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ExporterInfo {
    pub id: String,
    pub name: String,
    pub extension: String,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportRequest {
    #[serde(default)]
    pub query: Query,
    pub format: String,
    pub path: String,
    #[serde(default)]
    pub descending: bool,
    /// Redact the events with the profile's `[redact]` rules (a fresh salt per export).
    #[serde(default)]
    pub redact: bool,
    /// Replace an existing file at `path` (confirmed by the user); otherwise it is refused.
    #[serde(default)]
    pub overwrite: bool,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct ExportResult {
    pub format: String,
    pub path: String,
    pub events: usize,
    /// Matches per redaction rule (empty when not redacted).
    #[serde(default)]
    pub redactions: crate::redact::Counts,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageRequest {
    #[serde(default)]
    pub query: Query,
    #[serde(default)]
    pub offset: usize,
    #[serde(default = "default_limit")]
    pub limit: usize,
    #[serde(default)]
    pub descending: bool,
    #[serde(default)]
    pub anchor: Option<u32>,
}

fn default_limit() -> usize {
    500
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordView<'a> {
    pub id: u32,
    pub ts: Option<i64>,
    pub level: Level,
    /// Borrowed from the record, or owned when the redacted view changed it.
    pub message: Cow<'a, str>,
    pub template: Option<Cow<'a, str>>,
    pub exception: Option<Cow<'a, str>>,
    pub fields: Cow<'a, Map<String, Value>>,
    pub source: u32,
    pub source_name: &'a str,
    pub line: u32,
    /// The event's number in its source, by which the order of events goes.
    pub ordinal: u64,
    pub group: String,
    pub markers: Vec<&'a str>,
    /// Clock-skew offset applied to `ts` (the original is `ts - skewMs`); absent when none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skew_ms: Option<i64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page<'a> {
    pub total: usize,
    pub offset: usize,
    pub rows: Vec<RecordView<'a>>,
    pub anchor_index: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineRequest {
    #[serde(default)]
    pub query: Query,
    #[serde(default = "default_buckets")]
    pub buckets: usize,
    #[serde(default = "yes")]
    pub always_show_lifecycle: bool,
    /// Most lanes to answer with, at most [`MAX_LANES`]. [`Timeline::truncated_lanes`] says how many more there are.
    #[serde(default = "default_lanes")]
    pub lanes: usize,
}

/// The lanes of a timeline on screen.
pub const DEFAULT_LANES: usize = 500;
/// The most lanes that one timeline answers with, whatever the caller asks for.
pub const MAX_LANES: usize = 2_000;

impl TimelineRequest {
    /// How many lanes the answer may have.
    pub fn lane_limit(&self) -> usize {
        self.lanes.clamp(1, MAX_LANES)
    }
}

fn default_buckets() -> usize {
    400
}
fn default_lanes() -> usize {
    DEFAULT_LANES
}
fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkerCluster {
    pub kind: String,
    pub bucket: usize,
    pub ts: i64,
    pub id: EventId,
    pub count: u32,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Lane {
    pub key: String,
    pub first: i64,
    pub last: i64,
    pub total: usize,
    pub matched: usize,
    pub density: Vec<u32>,
    pub markers: Vec<MarkerCluster>,
    /// Ids of the sources with events in the lane, ascending (at most [`MAX_LANE_SOURCES`]).
    pub sources: Vec<u32>,
}

/// Most source ids a timeline lane lists.
pub const MAX_LANE_SOURCES: usize = 16;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Timeline {
    /// From the beginning of the first bucket to the last time in the last one. `None`: no event of the query has a time.
    pub span: Option<TimeSpan>,
    pub bucket_ms: f64,
    pub histogram: Vec<[u32; 6]>,
    pub lanes: Vec<Lane>,
    /// The lanes that were left out because of [`TimelineRequest::lanes`]: those that start last.
    pub truncated_lanes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FacetRequest {
    #[serde(default)]
    pub query: Query,
    pub field: String,
    #[serde(default = "default_facet_limit")]
    pub limit: usize,
    /// Only the values that contain this text, in capitals or not (empty: all values). Every value of the field is looked
    /// at, not only the most frequent ones. A longer text is cut to [`MAX_FACET_SEARCH`] characters.
    #[serde(default)]
    pub search: String,
}

/// Most characters of [`FacetRequest::search`] that are used.
pub const MAX_FACET_SEARCH: usize = 200;

impl FacetRequest {
    /// How many values the answer lists at most.
    pub fn most(&self) -> usize {
        self.limit.clamp(1, COUNTED_VALUES.limit() as usize)
    }

    /// The text looked for, ready for [`facet_value_matches`]; `None` when there is none.
    pub fn needle(&self) -> Option<String> {
        let t = self.search.trim();
        (!t.is_empty()).then(|| facet_fold(&t.chars().take(MAX_FACET_SEARCH).collect::<String>()))
    }
}

/// Small letters as the store's `lower()` makes them: one character at a time, each by its first small letter. Both stores
/// must do it alike, or a value would be found in one of them only (`İ` becomes `i`; `str::to_lowercase` adds a dot to it, and
/// writes the last sigma of a word in another way).
fn facet_fold(s: &str) -> String {
    s.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect()
}

/// Whether a value holds the text of [`FacetRequest::needle`].
pub fn facet_value_matches(needle: &str, value: &str) -> bool {
    facet_fold(value).contains(needle)
}

fn default_facet_limit() -> usize {
    50
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FacetValue {
    pub value: String,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Facet {
    pub field: String,
    /// The values that were asked for, the most frequent first.
    pub values: Bounded<Vec<FacetValue>>,
    /// Events that have the field, with any value.
    pub total: usize,
}

impl Facet {
    /// `values` are the most frequent of `distinct`.
    pub fn new(field: &str, values: Vec<FacetValue>, distinct: u64, total: usize) -> Facet {
        let shown = values.len() as u64;
        let cut = Cut::counted_top(&COUNTED_VALUES, FieldPath::lit("values"), shown, distinct, highest("count"), 0);
        Facet {
            field: field.to_string(),
            values: Bounded::with(values, cut),
            total,
        }
    }

    /// The answer to `req` from the count of every value.
    pub fn of_counts(req: &FacetRequest, mut counts: HashMap<String, usize>, total: usize) -> Facet {
        if let Some(needle) = req.needle() {
            counts.retain(|value, _| facet_value_matches(&needle, value));
        }
        let distinct = counts.len() as u64;
        let mut values: Vec<FacetValue> = counts.into_iter().map(|(value, count)| FacetValue { value, count }).collect();
        values.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.value.cmp(&b.value)));
        values.truncate(req.most());
        Facet::new(&req.field, values, distinct, total)
    }

    /// How many different values there are, the ones not listed included.
    pub fn distinct(&self) -> Total {
        found(&self.values)
    }
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartRequest {
    #[serde(default)]
    pub query: Query,
    #[serde(default)]
    pub chart_id: Option<String>,
    #[serde(default)]
    pub def: Option<ChartDef>,
    #[serde(default = "default_buckets")]
    pub buckets: usize,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct ChartSeries {
    pub key: String,
    pub points: Vec<(i64, Option<f64>)>,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct LifecycleEvent {
    pub kind: String,
    pub ts: i64,
    pub group: String,
    pub id: EventId,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartData {
    pub def: ChartDef,
    pub from: i64,
    pub to: i64,
    pub bucket_ms: i64,
    /// The biggest ones; the others are added up in the last one, "Other".
    pub series: Bounded<Vec<ChartSeries>>,
    /// The first starts, stops and failures between `from` and `to`.
    pub lifecycle: Bounded<Vec<LifecycleEvent>>,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractPreviewRequest {
    pub toml: String,
    pub extractor: String,
    #[serde(default)]
    pub query: Query,
    #[serde(default = "default_preview_limit")]
    pub limit: usize,
}

fn default_preview_limit() -> usize {
    20
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct ExtractSpan {
    pub name: String,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractSample {
    pub record_id: EventId,
    pub text: String,
    pub spans: Vec<ExtractSpan>,
    pub values: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct ExtractPreview {
    pub candidates: usize,
    pub matches: usize,
    pub failed: usize,
    /// The first matches.
    pub samples: Bounded<Vec<ExtractSample>>,
    /// Why the extractor could not be tried; the other fields say nothing then.
    pub error: Option<String>,
}

impl ExtractPreview {
    /// The extractor could not be tried.
    pub fn failed(error: String) -> ExtractPreview {
        ExtractPreview {
            candidates: 0,
            matches: 0,
            failed: 0,
            samples: Bounded::complete(Vec::new()),
            error: Some(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_looked_for_among_the_values_is_folded_as_the_store_folds() {
        let needle = |search: &str| {
            let text = serde_json::json!({ "field": "f", "search": search });
            serde_json::from_value::<FacetRequest>(text).unwrap().needle()
        };
        assert_eq!((needle(""), needle("  \t ")), (None, None));
        assert_eq!(needle("  Web-02 ").as_deref(), Some("web-02"));
        assert_eq!(needle(&"Ab".repeat(MAX_FACET_SEARCH)).unwrap().chars().count(), MAX_FACET_SEARCH);
        // The full small letters of `İ` are two characters, and a last sigma has a form of its own.
        assert_eq!(
            (facet_fold("İstanbul").as_str(), facet_fold("ΟΔΟΣ ß").as_str()),
            ("istanbul", "οδοσ ß")
        );
        assert!(facet_value_matches("stanbul-gate", "İstanbul-Gateway") && !facet_value_matches("gateway", "Order-Service"));
    }

    #[test]
    fn a_long_line_ends_with_an_ellipsis_and_a_whole_one_does_not() {
        let whole = "é".repeat(MAX_LINE_CHARS);
        assert_eq!(SourceLine::new(1, &format!("{whole}\r")).text, whole);
        assert_eq!(SourceLine::new(1, &format!("{whole}x")).text, format!("{whole}…"));
    }
}

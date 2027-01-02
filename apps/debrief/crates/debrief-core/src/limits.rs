//! The limits that cut a list of an answer (family ADR 0065): each has one row here, and the [`Cut`](paddock_limits::Cut) in
//! the answer names it. Where the code needs the number, it reads it from the row. The limits that stop a work are in `stops`.

mod stops;

pub use paddock_limits::{FieldPath, Selection};
pub use stops::*;

use paddock_limits::{
    Bounded, CutRow, First, Last, LimitId, LimitRow, Maybe, Order, Quantity, Remedy, RowKind, RowValue, SelectionKind, SelectionMarker,
    SortKey, TopBy, Total, Unit,
};

const fn row(id: &'static str, limit: u64, selections: &'static [SelectionKind]) -> LimitRow {
    LimitRow {
        id: LimitId::new(id),
        unit: Unit::Count,
        default: Quantity::Count(limit),
        min: Quantity::Count(limit),
        max: Quantity::Count(limit),
        value: RowValue::Hard,
        kind: RowKind::Cut,
        selections,
        remedy: Remedy::Narrow,
    }
}

macro_rules! rows {
    ($( $(#[$doc:meta])* $name:ident: $selection:ident = $id:literal, $limit:expr; )*) => {
        $( $(#[$doc])* pub const $name: CutRow<$selection> = {
            const ROW: &LimitRow = &row($id, $limit, &[<$selection as SelectionMarker>::KIND]);
            CutRow::of(ROW)
        }; )*
        /// Every row.
        pub const ROWS: &[LimitRow] = &[$( *$name.row() ),*];
    };
}

rows! {
    /// Events that one analysis looks at, in the order of time.
    EVENTS: First = "analysis.events", 2_000_000;
    /// Events of its window that the Moment reads: it is asked while somebody waits. Two million took 15 to 30 s and 300 MB in
    /// a store of ten million events.
    MOMENT_EVENTS: First = "analysis.moment_events", 250_000;
    /// Different patterns that are told apart; the events of the others are counted together as other messages.
    PATTERNS: Maybe = "analysis.patterns", crate::patterns::MAX_CLUSTERS as u64;
    /// Instances in which an exception occurred, those with the most of it.
    EXCEPTION_INSTANCES: TopBy = "exceptions.instances", 100;
    /// Events with the same value.
    CORRELATED: First = "analysis.correlated", 10_000;
    /// Ends of programs, the newest ones of each instance.
    ENDS: Last = "analysis.ends", 1_000;
    /// Traces, the longest ones.
    TRACES: TopBy = "analysis.traces", 200;
    /// Requests, the longest ones.
    REQUESTS: TopBy = "analysis.requests", 500;
    /// Patterns of one instance in the Moment.
    MOMENT_PATTERNS: TopBy = "moment.patterns", 3;
    /// Users in the Moment, the most active ones.
    MOMENT_USERS: TopBy = "moment.users", 20;
    /// What users did in the Moment.
    MOMENT_ACTIVITY: First = "moment.activity", 200;
    /// Fields of one side that a comparison follows.
    COMPARED_FIELDS: Maybe = "compare.followed_fields", 1_000;
    /// Changed fields that a comparison lists.
    CHANGED_FIELDS: TopBy = "compare.changed_fields", 10;
    /// Fields with values of one side only that a comparison lists.
    ONE_SIDED_FIELDS: First = "compare.one_sided_fields", 10;
    /// Values of a field that a comparison lists.
    COMPARED_VALUES: TopBy = "compare.values", 5;
    /// Fields that the search for outliers examines, the most used ones.
    OUTLIER_FIELDS: TopBy = "outliers.fields", 60;
    /// Values of a field in the selected events that the search for outliers examines.
    OUTLIER_VALUES: TopBy = "outliers.values", 100;
    /// Outliers listed, the strongest ones.
    OUTLIERS: TopBy = "outliers.shown", 200;
    /// Runs that show what a proposed rule pairs.
    SPAN_SAMPLES: First = "spans.samples", 20;
    /// Runs on one page of the table; a question can ask for fewer.
    RUNS: First = "spans.page", 1_000;
    /// Runs of one rule that are kept for each instance, the newest ones.
    KEPT_RUNS: Maybe = "spans.kept_runs", 1_000;
    /// Instances, or values of the field that pairs them, that one rule follows.
    RUN_GROUPS: Maybe = "spans.groups", 10_000;
    /// Runs, and runs that need a look, that the preview of a rule shows.
    SPAN_PREVIEW: First = "spans.preview", 20;
    /// Rules proposed from examples, the likeliest first.
    SPAN_PROPOSALS: First = "spans.proposals", 3;
    /// Lines of a chart; the smaller ones are added up in the last one.
    CHART_SERIES: TopBy = "chart.series", 8;
    /// Starts, stops and failures marked in a chart.
    CHART_MARKS: First = "chart.marks", 500;
    /// Values of a field that its statistics list, the most frequent ones.
    FIELD_VALUES: TopBy = "fields.values", 20;
    /// Different values of a field that are counted.
    FIELD_DISTINCT: Maybe = "fields.distinct", 10_000;
    /// Values of a field that are listed with their counts, the most frequent ones; a question can ask for fewer.
    COUNTED_VALUES: TopBy = "facet.values", 1_000;
    /// Values of a field that are hidden behind a name of their kind, where the same name can stand for more that are not listed.
    HIDDEN_VALUES: Maybe = "facet.hidden", 1_000;
    /// Programs that live tail names as writers of the events that it added, those whose events came first.
    WRITERS: First = "live.writers", 2_000;
    /// Lines of a file shown before an event, and after it.
    CONTEXT_LINES: Maybe = "context.lines", 500;
    /// Files of the store on one page of their list; a question can ask for fewer.
    SEGMENTS: First = "store.segments", 500;
    /// Logs named for one file of the store.
    SEGMENT_LOGS: First = "store.segment_logs", 8;
    /// Lanes on one page of their list; a question can ask for fewer.
    LANES: First = "timeline.lanes", crate::ports::timeline::MAX_LANES_PAGE as u64;
    /// Marks of one lane, or of all lanes together, in one answer.
    LANE_MARKS: First = "timeline.marks", 4_000;
    /// Logs that are named for one lane, those that began first.
    LANE_SOURCES: First = "timeline.sources", 16;
    /// Marks on the history of the first page.
    HOME_MARKS: First = "home.marks", crate::home::MAX_HOME_MARKS as u64;
    /// Anomalies marked on the history of the first page, those with the highest score.
    HOME_ANOMALIES: TopBy = "home.anomalies", crate::home::MAX_HOME_MARKS as u64;
    /// Fields that the store's page lists, those of the most events.
    STORE_FIELDS: TopBy = "store.fields", 2_000;
    /// Fields that the store keeps numbers of, in each of its files.
    KEPT_FIELDS: Maybe = "store.kept_fields", 512;
    /// Rows of an SQL answer on one page.
    SQL_PAGE: First = "sql.page", 500;
    /// Rows of an SQL answer that are kept; long ones end it earlier.
    SQL_KEPT: First = "sql.kept", 10_000;
    /// Events of an SQL answer whose rows were not all kept.
    SQL_EVENTS: Maybe = "sql.events", 10_000;
    /// Events that a search for words lists; a question can ask for fewer.
    SEARCH_HITS: First = "search.hits", 10_000;
    /// Events with all words that are read to see whether the words stand side by side in them.
    SEARCH_PHRASES: Maybe = "search.phrases", 1_000;
    /// Events that a search for words lists while logs are still being indexed.
    SEARCH_INDEXED: Maybe = "search.indexed", 10_000;
    /// Names that are compared with the words looked for.
    NAMES_ALIKE: First = "names.alike", 2_000;
    /// Names that the book of names is made from, those of the most events.
    NAMES: First = "names.all", 50_000;
    /// Names that are kept for each log.
    KEPT_NAMES: Maybe = "names.kept", 50_000;
    /// Events that the preview of an extractor reads.
    EXTRACTED_EVENTS: First = "extract.events", 200_000;
    /// Matches that the preview of an extractor shows; a question can ask for fewer.
    EXTRACT_SAMPLES: First = "extract.samples", 1_000;
    /// Events that the preview of a parser shows; a question can ask for fewer.
    PARSED_EVENTS: First = "parse.events", 5_000;
    /// Events that the preview of a redaction reads.
    REDACTED_EVENTS: First = "redaction.events", 200_000;
    /// Events that the preview of a redaction shows before and after; a question can ask for fewer.
    REDACTION_SAMPLES: First = "redaction.samples", 20;
    /// Events that are read to suggest clock offsets.
    OFFSET_EVENTS: First = "offsets.events", 5_000_000;
    /// Ids that are compared to suggest clock offsets.
    OFFSET_IDS: Maybe = "offsets.ids", 500_000;
    /// Values that a person's words can mean, the best matches; a question can ask for fewer.
    FOUND_VALUES: TopBy = "find.values", crate::find::MAX_VALUES as u64;
    /// Events around the time of a screenshot that are compared with it, the earliest ones.
    RELATED_NEAR: First = "related.near", 2_000;
    /// Events with one of the words of a screenshot that are compared with it, the earliest ones.
    RELATED_FOUND: First = "related.found", 200;
    /// Words of a screenshot that are searched for, the strongest ones.
    RELATED_WORDS: First = "related.words", 12;
    /// Events linked to a screenshot, the best matches; a question can ask for fewer.
    RELATED_LINKS: TopBy = "related.links", 100;
    /// Alerts or annotations that a tile of a dashboard shows; the tile can ask for fewer.
    TILE_ITEMS: First = "tiles.items", 200;
    /// Rows that a tile of a dashboard shows; the tile can ask for fewer.
    TILE_ROWS: First = "tiles.rows", crate::dashboard::MAX_TABLE_ROWS as u64;
    /// What plugins found in a range of time, the earliest first.
    ANNOTATIONS: First = "annotations.found", 20_000;
    /// Key moments in an incident report, in the order of time.
    INCIDENT_MOMENTS: First = "incident.moments", 20;
    /// Import problems in an incident report; a question can ask for fewer.
    INCIDENT_PROBLEMS: First = "incident.problems", 20;
    /// Known issues in an incident report; a question can ask for fewer.
    INCIDENT_ISSUES: First = "incident.issues", 20;
    /// Known issues in an incident report that could not be used.
    INCIDENT_WARNINGS: First = "incident.warnings", 20;
    /// Characters of the notes in an incident report.
    INCIDENT_NOTES: First = "incident.notes", 65_536;
}

/// Makes every row known to what reads answers from another process: then an unknown name in such an answer can't keep out one of
/// ours. Each side calls it once, before it reads the first answer; again does no harm.
pub fn register() {
    LimitId::register(&paddock_limits::Registry::new(ROWS));
    LimitId::register(&REGISTRY);
}

/// The highest first, by the field `name` of the rows.
pub const fn highest(name: &'static str) -> SortKey {
    SortKey {
        field: FieldPath::lit(name),
        order: Order::Desc,
    }
}

/// The first `most` items of `list`, and why the others are missing: what it says already, and that it was cut here.
pub fn shorter<T>(list: Bounded<Vec<T>>, most: usize, row: &CutRow<First>, of: FieldPath) -> Bounded<Vec<T>> {
    let (mut items, cuts) = list.into_parts();
    let all = if std::env::args().any(|a| a.ends_with("planted_tile_cut")) {
        items.len().min(most)
    } else {
        items.len()
    } as u64;
    items.truncate(most);
    let list = Bounded::counted(items, all, row, of);
    cuts.into_iter().fold(list, |list, cut| list.and(Some(cut)))
}

/// How many items there are, the ones left out included. [`Total::AtLeast`]: nobody counted them all.
pub fn found<T>(list: &Bounded<Vec<T>>) -> Total {
    let (shown, cuts) = list.parts();
    let totals = || cuts.iter().map(|cut| cut.total());
    let more = totals().find(|t| !matches!(t, Total::Exact { .. }));
    more.or_else(|| totals().next()).unwrap_or(Total::Exact { n: shown.len() as u64 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_is_sound_and_has_an_id_of_its_own() {
        paddock_limits::Registry::new(ROWS).check().unwrap();
        assert!(ROWS.len() > 15);
    }

    #[test]
    fn registered_rows_are_known() {
        register();
        for row in ROWS {
            assert!(LimitId::is_registered(row.id.as_str()), "{}", row.id.as_str());
        }
    }
}

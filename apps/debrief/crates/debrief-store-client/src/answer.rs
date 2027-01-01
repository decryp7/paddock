//! What an answer of the store may be (Debrief ADR 0065; roadmap 2047): a [`Bounded`] value, which says what was left out of it, or
//! a type that is named here with the reason why it needs no such note. So a new row in the port table that answers with a
//! bare `Vec` doesn't compile.
//!
//! The old forms are named here too, until commit 6b of roadmap 2047 changes them. [`ANSWERS`] says which rows still have one.

use crate::port_table::ty::*;
use debrief_core::analysis::run::{AnalysisRun, GroupsReply, TracesReply};
use debrief_core::ports::page::{PageReply as ScreenPage, ReadReply};
use debrief_core::ports::timeline::{BarsReply, LanesReply};
use debrief_core::ports::{Bounded, ImportReport, OpenedFiles};
use debrief_core::workspace::ProgressSnapshot;

/// How the one who reads an answer learns that something is missing in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tells {
    /// Each list in it is a [`Bounded`], with what was left out.
    Cuts,
    /// In another way, or nothing can be left out: how, or why.
    Otherwise(&'static str),
    /// Not everywhere. It gets its new form in commit 6b.
    NotYet,
}

/// An answer of the store.
pub trait Answer {
    const TELLS: Tells;
}

/// It sees the list itself. A bare list inside `T` is not seen here: whoever writes `T` bounds that one too.
impl<T> Answer for Bounded<T> {
    const TELLS: Tells = Tells::Cuts;
}

/// A kept result tells what its lists tell.
impl<T: Answer> Answer for AnalysisRun<T> {
    const TELLS: Tells = T::TELLS;
}

impl<T> Answer for Analyzed<T> {
    const TELLS: Tells = Tells::NotYet;
}

macro_rules! answers {
    ($( $tells:expr => $($t:ty),+ ; )*) => { $($( impl Answer for $t { const TELLS: Tells = $tells; } )+)* };
}

/// One thing, or a set that the program itself limits (levels, columns).
const VALUE: Tells = Tells::Otherwise("one value");

answers! {
    Tells::Cuts => GroupsReply, TracesReply, LanesReply;
    Tells::Otherwise("one row for each lane asked for, whose state says how far its bars can be trusted") => BarsReply;
    Tells::Otherwise("nobody knows a page's place and total always: `scroll`, `first` and `stopped` say where it stands") => ScreenPage;
    Tells::Otherwise("it never stops early, and `matches` says how many there are") => ReadReply;
    Tells::Otherwise("nothing, or the handle of an import") => (), ImportSession;
    Tells::Otherwise("everything that was opened and removed: a store that is opened again needs all of it") => OpenedFiles;
    Tells::Otherwise("one entry for each source that the person set") => ClockOffsets, OffsetChange;
    VALUE => bool, u64, Option<QlError>, CatalogueStatus, ExportResult, FixEvaluation, IndexStatus, MaintenanceReport, Profile,
        ProgressSnapshot, ProjectManifest, RedactedExport, SqlExportResult, StoreIndex, StoreMemory, StoreOverview;
    Tells::NotYet => CatalogueReply, ChartData, ExtractPreview, Facet, FieldStats, ImportReport, PageReply, ParsePreview, ParserChange,
        PartialMatches, QlResult, RedactionSummary, RunsReply, SearchReply, SegmentsPage, SourceContext, SpanPreview, SpanProposal,
        SqlIds, SqlPage, SqlResult, SqlSchema, StoreFields, SuggestResult, SummaryReply, TailAppend, Timeline,
        Vec<Completion>, Vec<DiagnosticRow>, Vec<EventView>, Vec<ParserUse>, Vec<SourceId>, Vec<TailFile>;
}

/// One row of the port table and what its answer tells.
#[derive(Debug, Clone, Copy)]
pub struct RowAnswer {
    pub operation: &'static str,
    /// The type as the table writes it.
    pub answer: &'static str,
    pub tells: Tells,
}

/// The answers of the operations without a port method. One that is not here doesn't compile.
macro_rules! session_answer {
    (SessionProgress) => {
        session_answer!(@ "SessionProgress", ProgressSnapshot)
    };
    (SessionCancel) => {
        session_answer!(@ "SessionCancel", ())
    };
    (SessionWait) => {
        session_answer!(@ "SessionWait", ImportReport)
    };
    (OpenedFiles) => {
        session_answer!(@ "OpenedFiles", OpenedFiles)
    };
    (@ $op:literal, $t:ty) => {
        RowAnswer { operation: $op, answer: stringify!($t), tells: <$t as Answer>::TELLS }
    };
}

macro_rules! row_answers {
    ([]
     $( $trait:ident {
         plain { $( $kind:ident $pop:ident : fn $pm:ident ( $($pa:ident : & $pt:ty)? ) -> $pr:ty ; )* }
         custom { $( $cop:ident : fn $cm:ident ( $($ca:ident : $ct:ty),* ) -> $cr:ty = client $cc:ident, server $cs:ident ; )* }
     } )*
     ;
     wire_only { $( $wop:ident = server $ws:ident ; )* }
    ) => {
        /// Every row of the port table, in the table's order.
        pub const ANSWERS: &[RowAnswer] = &[ $(
            $( RowAnswer { operation: stringify!($pop), answer: stringify!($pr), tells: <$pr as Answer>::TELLS }, )*
            $( RowAnswer { operation: stringify!($cop), answer: stringify!($cr), tells: <$cr as Answer>::TELLS }, )*
        )* $( session_answer!($wop), )* ];
    };
}

crate::store_port_table!(row_answers, []);

#[cfg(test)]
mod tests {
    use super::*;
    use std::marker::PhantomData;

    /// Whether `T` is an [`Answer`]: the method of the type itself is taken only where its bound holds, else the trait's.
    struct Probe<T>(PhantomData<T>);
    trait Otherwise {
        fn is_answer(&self) -> bool {
            false
        }
    }
    impl<T> Otherwise for Probe<T> {}
    impl<T: Answer> Probe<T> {
        fn is_answer(&self) -> bool {
            true
        }
    }

    #[test]
    fn a_bare_list_is_no_answer_and_a_bounded_one_is() {
        assert!(!Probe::<Vec<u8>>(PhantomData).is_answer());
        assert!(!Probe::<AnalysisRun<Vec<u8>>>(PhantomData).is_answer(), "nor inside a kept result");
        assert!(Probe::<Bounded<Vec<u8>>>(PhantomData).is_answer());
        assert!(Probe::<AnalysisRun<Bounded<Vec<u8>>>>(PhantomData).is_answer());
    }

    #[test]
    fn each_row_that_does_not_tell_yet_is_named_here() {
        // Commit 6b takes a name out with each form that it changes. When the list is empty, `Tells::NotYet` goes too.
        const NOT_YET: &[&str] = &[
            "AppendTail",
            "Summary",
            "Page",
            "Events",
            "Timeline",
            "Facet",
            "Chart",
            "FieldStats",
            "SourceContext",
            "CompleteQuery",
            "Catalogue",
            "RunQuery",
            "Patterns",
            "ExceptionGroups",
            "Anomalies",
            "LastWords",
            "Compare",
            "Correlate",
            "Traces",
            "Requests",
            "Moment",
            "Overview",
            "Runs",
            "PreviewParse",
            "PreviewExtractor",
            "Parsers",
            "ClassifyParser",
            "PreviewSpans",
            "ProposeSpanRule",
            "EvaluateSpanRule",
            "SetParsers",
            "Problems",
            "Search",
            "PartialMatches",
            "StoreSegments",
            "StoreFields",
            "SqlSchema",
            "SqlRun",
            "SqlPage",
            "SqlIds",
            "RedactionSummary",
            "SuggestOffsets",
            "TailFiles",
            "SessionWait",
        ];
        let found: Vec<&str> = ANSWERS.iter().filter(|r| r.tells == Tells::NotYet).map(|r| r.operation).collect();
        assert_eq!(found, NOT_YET);
    }

    #[test]
    fn every_row_is_looked_at_and_no_list_is_called_one_value() {
        let rows: Vec<&str> = ANSWERS.iter().map(|r| r.operation).collect();
        assert_eq!(rows, crate::port_table::wire_names());
        for row in ANSWERS.iter().filter(|r| matches!(r.tells, Tells::Otherwise(_))) {
            assert!(
                !row.answer.contains("Vec"),
                "{} answers {} without saying what is missing",
                row.operation,
                row.answer
            );
        }
    }
}

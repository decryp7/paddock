//! What an event's number inside its source means (API design 2.2). The number is part of the order of all events
//! ([`crate::ports::page::PageKey`]): time, source, this number, event id.

use serde::{Deserialize, Serialize};

/// What orders the events of one source. Each importer says it; there is no default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OrdinalKind {
    /// The line on which the event begins, counted from 1 (text files).
    Line,
    /// A number that the format itself carries, such as the record number of an event log. It may repeat and nothing checks
    /// it: both events are kept, and the event id decides between them (the user, 12 November 2026).
    RecordNumber,
    /// The place of the record in the file, counted by the reader (a CSV row, a video frame).
    Position,
}

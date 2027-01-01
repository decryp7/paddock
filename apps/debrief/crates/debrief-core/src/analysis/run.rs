//! The answer of an analysis whose rows the store keeps, so that more of them can be asked for later (API design 14.6).
//! What was left out stands in the [`Bounded`] of each list.

use super::WaterfallRow;
use crate::api::TraceSummary;
use crate::exceptions::ExceptionGroup;
use crate::ports::page::{required, DataVersion};
use crate::query::Query;
use paddock_limits::{Bounded, Cut, Limit, Page};
use serde::{Deserialize, Serialize};

/// The number of a kept result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AnalysisRunId(u64);

impl AnalysisRunId {
    pub fn new(number: u64) -> AnalysisRunId {
        AnalysisRunId(number)
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

/// An analysis's first answer. "Show more" asks again with `run` and the page; when the kept result is gone, that is
/// [`StoreError::ResultGone`](crate::ports::StoreError::ResultGone), never rows of another version.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[must_use]
pub struct AnalysisRun<T> {
    /// `None`: nothing was kept, for example because logs are being read in.
    #[serde(deserialize_with = "required")]
    pub run: Option<AnalysisRunId>,
    pub result: T,
    pub version: DataVersion,
}

impl<T> AnalysisRun<T> {
    /// An answer that isn't kept: there is no more of it to ask for.
    pub fn not_kept(result: T, version: DataVersion) -> AnalysisRun<T> {
        AnalysisRun {
            run: None,
            result,
            version,
        }
    }
}

/// The two lists of the traces.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[must_use]
pub struct TracesReply {
    pub traces: Bounded<Vec<TraceSummary>>,
    pub waterfall: Bounded<Vec<WaterfallRow>>,
}

impl TracesReply {
    /// The traces, when no single one was asked for.
    pub fn list_of(traces: Bounded<Vec<TraceSummary>>) -> TracesReply {
        TracesReply {
            traces,
            waterfall: Bounded::complete(Vec::new()),
        }
    }

    /// The waterfall of the one that was asked for.
    pub fn waterfall_of(rows: Vec<WaterfallRow>) -> TracesReply {
        TracesReply {
            traces: Bounded::complete(Vec::new()),
            waterfall: Bounded::complete(rows),
        }
    }

    /// The same with `cut` at both lists: not all events were looked at.
    pub fn and(self, cut: Option<Cut>) -> TracesReply {
        TracesReply {
            traces: self.traces.and(cut.clone()),
            waterfall: self.waterfall.and(cut),
        }
    }
}

/// Which of them "show more" asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TraceList {
    Traces,
    Waterfall,
}

/// The groups of the exceptions.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupsRequest {
    pub query: Query,
    /// The kept result to go on with. `None`: a new question.
    #[serde(deserialize_with = "required")]
    pub run: Option<AnalysisRunId>,
    pub page: GroupsPage,
}

/// Which part of the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GroupsPage {
    At(Page),
    /// The page that holds this group, when the pages have `limit` rows each: a jump from the search.
    /// [`GroupsReply::sought`] says where in the page it stands.
    Holding {
        fingerprint: Box<str>,
        limit: Limit,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[must_use]
pub struct GroupsReply {
    /// The page, and which part of the list it is.
    pub groups: Bounded<Vec<ExceptionGroup>>,
    /// The answer to [`GroupsPage::Holding`]. `None`: no group was sought.
    #[serde(deserialize_with = "required")]
    pub sought: Option<Sought>,
}

/// What became of the group that was sought. When it wasn't found, the first page comes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Sought {
    /// It is `groups[n]`.
    Found(u32),
    /// The whole list was looked through, and it isn't there (any more).
    NotThere,
    /// It isn't in the part that is known, and this is why not all is known: logs are still being read in, or the list was cut.
    NotKnown(Box<str>),
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_result_that_was_not_kept_says_so_and_a_missing_number_is_an_error() {
        let whole = json!({"run": null, "result": {"result": [1, 2], "cuts": []}, "version": 4});
        let run: AnalysisRun<Bounded<Vec<u32>>> = serde_json::from_value(whole.clone()).unwrap();
        assert_eq!((run.run, run.version), (None, DataVersion::new(4)));
        assert_eq!(serde_json::to_value(&run).unwrap(), whole);
        let mut v = whole;
        v.as_object_mut().unwrap().remove("run");
        let error = serde_json::from_value::<AnalysisRun<Bounded<Vec<u32>>>>(v).unwrap_err();
        assert_eq!(error.to_string(), "missing field `run`");
    }

    #[test]
    fn a_group_that_was_sought_is_found_or_not_there_or_not_known_and_never_just_missing() {
        let reply = |sought| json!({"groups": {"result": [], "cuts": []}, "sought": sought});
        for (wire, sought) in [
            (json!(null), None),
            (json!({"found": 7}), Some(Sought::Found(7))),
            (json!("notThere"), Some(Sought::NotThere)),
            (
                json!({"notKnown": "logs are being read in"}),
                Some(Sought::NotKnown("logs are being read in".into())),
            ),
        ] {
            let got: GroupsReply = serde_json::from_value(reply(wire.clone())).unwrap();
            assert_eq!(got.sought, sought);
            assert_eq!(serde_json::to_value(&got).unwrap(), reply(wire));
        }
        let error = serde_json::from_value::<GroupsReply>(json!({"groups": {"result": [], "cuts": []}})).unwrap_err();
        assert_eq!(error.to_string(), "missing field `sought`");
    }
}

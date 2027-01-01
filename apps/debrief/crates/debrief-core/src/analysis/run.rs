//! The answer of an analysis whose rows the store keeps, so that more of them can be asked for later (API design 14.6).
//! It takes the place of [`crate::ports::Analyzed`]; what was left out stands in the [`Bounded`] of each list.

use super::WaterfallRow;
use crate::api::TraceSummary;
use crate::ports::page::{required, DataVersion};
use paddock_limits::Bounded;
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
    /// `None`: nothing was kept, because logs are being read in.
    #[serde(deserialize_with = "required")]
    pub run: Option<AnalysisRunId>,
    pub result: T,
    pub version: DataVersion,
}

/// The two lists of the traces.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[must_use]
pub struct TracesReply {
    pub traces: Bounded<Vec<TraceSummary>>,
    pub waterfall: Bounded<Vec<WaterfallRow>>,
}

/// Which of them "show more" asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TraceList {
    Traces,
    Waterfall,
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
}

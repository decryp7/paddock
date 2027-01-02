//! Import problems, aggregated per kind (ADR 0014 §5). The types are part of the plugin contract
//! (`debrief_plugin_api::problems`): plugin importers report them too.

pub use debrief_plugin_api::problems::{Problem, ProblemKind, Problems, MAX_SAMPLES};

/// What the note says of a followed file whose last line is not among the events yet.
pub const HELD_BACK: &str = "the last line of the file is held back until it is sure that no more of it comes";

/// The note for such a file.
pub(crate) fn held_back() -> Problem {
    Problem::left_out(0, HELD_BACK.into())
}

/// The note for a file opened at its end, of which the first `bytes` were not read (`None`: nothing stood there).
pub(crate) fn stood_before(bytes: u64) -> Option<Problem> {
    (bytes > 0).then(|| {
        let which = format!(
            "the first {} of the file stood in it before it was opened at its end, and were not read; how many events that is, nobody counted",
            crate::settings::format_bytes(bytes)
        );
        Problem::left_out(0, which)
    })
}

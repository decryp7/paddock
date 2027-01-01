//! The leak guard against the loaded logs: what of a text (an address, a search, typed words) may leave, read by [`crate::web::read`]
//! with the names and sentences that the logs know.

use crate::access::StoreRef;
use crate::web::{in_logs, names_in, read, NamesInText, RULES};
pub use crate::web::{Exit, LeakReport, Segment};

/// Reads `text` against the loaded logs.
pub fn check_store(store: StoreRef<'_>, text: &str, exit: Exit) -> LeakReport {
    read(
        text,
        exit,
        &store.with(|s| names_in(s, text)),
        &|run| store.with(|s| in_logs(s, run)),
        RULES,
    )
}

/// Reads an address that stands on a page which this chat has loaded: it is the web's own text, and only a name that the logs know stays.
pub fn check_linked(store: StoreRef<'_>, text: &str) -> LeakReport {
    let names: NamesInText = store.with(|s| names_in(s, text));
    LeakReport::linked(text, &names)
}

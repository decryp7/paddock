//! Web content for the assistant. The AI never searches the web itself: the user browses in Debrief's internal
//! browser and hands pages over (see `crate::browser`). This module holds what that needs: the privacy guard
//! that builds redacted queries and redacts page text, names known from the logs, host classification and
//! the quoting that marks web text as untrusted data.

mod hosts;
mod leaving;
mod privacy;
mod terms;
mod untrusted;

pub use hosts::{is_loopback_host, is_private_host};
#[cfg(test)]
pub(crate) use leaving::guard;
pub use leaving::{read, Exit, Harmless, LeakReport, Rules, Segment, Verdict, RULES};
pub use privacy::{compose_query, public_type_name, redact, redact_text, QueryIntent, SafeQuery, MAX_QUERY_CHARS};
pub use terms::{find_name, in_logs, names_in, InLogs, NamesInText};
pub use untrusted::{quote_untrusted, CLOSE_TAG, OPEN_TAG, UNTRUSTED_REMINDER};

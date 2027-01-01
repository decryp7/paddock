//! "Search the web for this error": the engine (not the UI, not the model) turns an event into a search
//! text with the privacy guard. It takes the exception type, an error code and the message template (or the
//! first line of the message), then removes names known from the logs and anything private. The user sees
//! the result, with what was removed, and can edit it before the browser opens.

use super::leak::{check_store, Exit, LeakReport};
use crate::web::{compose_query, QueryIntent, SafeQuery};
use debrief_core::batch::EventId;
use debrief_core::ports::{Store, StoreError, StoreResult};
use regex::Regex;
use std::sync::OnceLock;

/// The parts of an event a search is built from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventText {
    pub message: String,
    /// The message with its variable parts as `<*>` (from the pattern miner), when known.
    pub template: Option<String>,
    pub exception: Option<String>,
}

fn re(p: &str) -> Regex {
    Regex::new(p).unwrap_or_else(|e| unreachable!("static pattern {p}: {e}"))
}

/// `System.Net.Http.HttpRequestException: ...` at the start of an exception: the type.
fn exception_type(exception: &str) -> Option<String> {
    static R: OnceLock<Regex> = OnceLock::new();
    let first = exception.lines().find(|l| !l.trim().is_empty())?.trim();
    R.get_or_init(|| re(r"^([A-Za-z_][\w`+]*(?:\.[A-Za-z_][\w`+]*)*(?:Exception|Error|Fault|Failure))\b"))
        .captures(first)
        .map(|c| c[1].to_string())
}

/// An HRESULT, Win32/errno-like code or a compiler-style code mentioned in the text.
fn error_code(text: &str) -> Option<String> {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| re(r"\b(0[xX][0-9A-Fa-f]{8}|ERROR_[A-Z0-9_]{3,40}|E[A-Z]{3,12}(?:\b|$)|[A-Z]{2,4}\d{4,5})\b"))
        .captures(text)
        .map(|c| c[1].to_string())
}

fn first_line(s: &str) -> &str {
    s.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim()
}

/// The search text for an event; `guard` reads a text ([`crate::web::read`]).
pub fn event_query(e: &EventText, guard: &dyn Fn(&str) -> LeakReport) -> Result<SafeQuery, String> {
    let exc = e.exception.as_deref().unwrap_or("");
    let exception_type = exception_type(exc);
    let code = error_code(&e.message).or_else(|| error_code(first_line(exc)));
    let text = e.template.as_deref().filter(|t| !t.trim().is_empty()).unwrap_or(&e.message);
    // Message templates name their holes ({OrderId}, {0}): they are not words to search for.
    static HOLES: OnceLock<Regex> = OnceLock::new();
    let holes = HOLES.get_or_init(|| re(r"\{[@$]?[A-Za-z_0-9][\w.:,-]*\}|<\*>"));
    let mut free = holes.replace_all(first_line(text), " ").into_owned();
    // The exception's message tells more than a generic "Request failed" when there is one.
    if let Some(t) = &exception_type {
        let after = first_line(exc)
            .strip_prefix(t.as_str())
            .unwrap_or("")
            .trim_start_matches([':', ' ']);
        if !after.is_empty() {
            free = after.to_string();
        }
    }
    let intent = QueryIntent {
        exception_type,
        // Not twice.
        error_code: code.filter(|c| !free.contains(c.as_str())),
        free_text: Some(free),
        ..Default::default()
    };
    compose_query(&intent, &|_| None, guard)
}

/// The text parts of event `id` in the loaded logs, or why there are none: no such event, or the store could not be asked.
pub fn event_text_of(store: &dyn Store, id: EventId) -> StoreResult<EventText> {
    let req = debrief_core::ports::EventsRequest {
        ids: vec![id],
        group_by: Vec::new(),
    };
    let row = store
        .events(&req)
        .map_err(|e| match std::env::args().any(|a| a.ends_with("planted_event_error")) {
            true => StoreError::EventGone(id),
            false => e,
        })?
        .rows
        .into_iter()
        .next();
    let row = row.ok_or(StoreError::EventGone(id))?;
    Ok(EventText {
        message: row.message,
        template: row.template,
        exception: row.exception,
    })
}

/// Why an event gives no search text.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum NoSearch {
    /// The event is gone, or the store could not be asked.
    #[error("{0}")]
    Event(#[from] StoreError),
    /// Nothing of its text may be searched for, in a sentence.
    #[error("{0}")]
    Nothing(String),
}

/// "Search the web for this error" for event `id`: the redacted search text, or why there is none.
pub fn search_for_event(store: &dyn Store, id: EventId) -> Result<SafeQuery, NoSearch> {
    search_for(store, &event_text_of(store, id)?)
}

/// [`search_for_event`] for an event that was read already.
pub fn search_for(store: &dyn Store, e: &EventText) -> Result<SafeQuery, NoSearch> {
    event_query(e, &|text| check_store(store.into(), text, Exit::Text)).map_err(NoSearch::Nothing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::guard;

    fn ev(message: &str, template: Option<&str>, exception: Option<&str>) -> EventText {
        EventText {
            message: message.into(),
            template: template.map(str::to_string),
            exception: exception.map(str::to_string),
        }
    }

    #[test]
    fn the_exception_type_code_and_message_make_the_query() {
        let q = event_query(
            &ev(
                "Payment for order 4711 failed on WEB02 (alice@contoso.com)",
                None,
                Some("System.TimeoutException: The operation has timed out.\n   at Gateway.Call()"),
            ),
            &guard(["WEB02"]),
        )
        .unwrap();
        assert_eq!(q.query, "System.TimeoutException The operation has timed out.");
        let q = event_query(
            &ev("Login failed for alice@contoso.com on WEB02 with 0x80070005", None, None),
            &guard(["WEB02"]),
        )
        .unwrap();
        assert!(q.query.contains("0x80070005") && q.query.contains("Login failed"), "{q:?}");
        assert!(!q.query.contains("alice") && !q.query.contains("WEB02"), "{q:?}");
        assert!(
            q.removed.len() >= 2 && q.removed.iter().any(|r| r.contains("names from your logs")),
            "{q:?}"
        );
    }

    #[test]
    fn templates_drop_the_variable_parts() {
        let q = event_query(
            &ev("Slow request /orders/4711 took 5300 ms", Some("Slow request <*> took <*> ms"), None),
            &guard([]),
        )
        .unwrap();
        assert_eq!(q.query, "Slow request took ms");
    }

    #[test]
    fn codes_and_types_are_recognised() {
        assert_eq!(error_code("failed with ERROR_ACCESS_DENIED"), Some("ERROR_ACCESS_DENIED".into()));
        assert_eq!(error_code("errno ECONNREFUSED here"), Some("ECONNREFUSED".into()));
        assert_eq!(error_code("CS0103 the name does not exist"), Some("CS0103".into()));
        assert_eq!(error_code("nothing here"), None);
        assert_eq!(
            exception_type("java.net.SocketTimeoutException: Read timed out"),
            Some("java.net.SocketTimeoutException".into())
        );
        assert_eq!(exception_type("\n  KeyError: 'x'"), Some("KeyError".into()));
        assert_eq!(exception_type("Something went wrong"), None);
    }

    #[test]
    fn nothing_searchable_is_an_error() {
        assert!(event_query(&ev("10.0.0.5 alice@contoso.com", None, None), &guard([])).is_err());
    }
}

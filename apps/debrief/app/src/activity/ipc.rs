//! Which operation of a window something belongs to: every entry of the activity log that one action of the user caused
//! has the same operation id.
//!
//! The window makes the id. It is checked (short, `[A-Za-z0-9-]`) before it is logged or passed on; anything else is ignored.

use std::sync::Mutex;

const MAX_OP_ID: usize = 64;

/// The operation id when it is well formed (never trusted as is).
pub fn valid_op_id(raw: &str) -> Option<String> {
    let ok = !raw.is_empty() && raw.len() <= MAX_OP_ID && raw.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    ok.then(|| raw.to_string())
}

/// Windows of the latest operations, so a domain event (which knows only its [`OpId`], often on another thread) is still
/// attributed to the window that sent it.
static OP_WINDOWS: Mutex<std::collections::VecDeque<(String, String)>> = Mutex::new(std::collections::VecDeque::new());
/// Most operations remembered (the oldest are forgotten).
const MAX_OP_WINDOWS: usize = 256;

/// Remembers that operation `op` came from `window`.
fn remember_window(op: &str, window: &str) {
    let mut w = crate::sync::lock(&OP_WINDOWS);
    if w.iter().any(|(o, win)| o == op && win == window) {
        return;
    }
    if w.len() >= MAX_OP_WINDOWS {
        w.pop_front();
    }
    w.push_back((op.to_string(), window.to_string()));
}

/// The window that sent operation `op`, while it is remembered.
pub(crate) fn window_of_op(op: &str) -> Option<String> {
    crate::sync::lock(&OP_WINDOWS)
        .iter()
        .rev()
        .find(|(o, _)| o == op)
        .map(|(_, w)| w.clone())
}

/// The calling operation's id, as an argument (`op: OpId`). Never fails: a missing or malformed one is `OpId(None)`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpId(pub Option<String>);

impl OpId {
    /// The operation `raw` of `window`, remembered so that what it causes is logged under that window.
    pub fn of(raw: Option<&str>, window: &str) -> OpId {
        let op = raw.and_then(valid_op_id);
        if let Some(op) = &op {
            remember_window(op, window);
        }
        OpId(op)
    }

    pub fn as_deref(&self) -> Option<&str> {
        self.0.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::{captured, domain_event, test_capture, Captured};

    #[test]
    fn op_ids_are_validated() {
        assert_eq!(valid_op_id("3f2a-9c"), Some("3f2a-9c".into()));
        assert_eq!(valid_op_id(""), None);
        assert_eq!(valid_op_id("a b"), None);
        assert_eq!(valid_op_id("x\n{\"@l\":\"Fatal\"}"), None);
        assert_eq!(valid_op_id(&"a".repeat(65)), None);
        assert_eq!(OpId::of(Some("a"), "main").as_deref(), Some("a"));
        assert_eq!(OpId::of(Some("bad id {\"@l\":\"Fatal\"}"), "main"), OpId(None));
        assert_eq!(OpId::of(None, "main"), OpId(None));
    }

    fn event(op: &str) -> Captured {
        captured()
            .into_iter()
            .find(|c| c.message == "export.written" && c.props.get("OperationId").is_some_and(|o| o == op))
            .expect("domain event")
    }

    #[test]
    fn domain_events_carry_the_operation_that_caused_them_and_no_secret() {
        let _g = test_capture();
        let op = OpId::of(Some("op-save"), "w-ipc");
        domain_event("export.written", op.as_deref(), &[("Profile", "default"), ("ApiKey", "sk-1")]);
        let e = event("op-save");
        assert_eq!(e.props["Window"], "w-ipc");
        assert_eq!(e.props["Operation"], "export.written");
        assert_eq!(e.props["Kind"], "domain");
        assert_eq!(e.props["ApiKey"], "***");
        // It is a breadcrumb too.
        assert!(crate::activity::breadcrumbs(Some("w-ipc"), 5)
            .iter()
            .any(|b| b.operation == "export.written"));
    }

    #[test]
    fn domain_events_on_another_thread_keep_the_window_that_sent_them() {
        let _g = test_capture();
        OpId::of(Some("op-async-1"), "w-ipc");
        std::thread::spawn(|| domain_event("export.written", Some("op-async-1"), &[]))
            .join()
            .unwrap();
        assert_eq!(event("op-async-1").props["Window"], "w-ipc");
        // An operation no window sent has none.
        domain_event("export.written", Some("op-never-sent"), &[]);
        let e = event("op-never-sent");
        assert!(!e.props.contains_key("Window"), "{:?}", e.props);
    }

    #[test]
    fn the_windows_of_operations_are_bounded() {
        for i in 0..MAX_OP_WINDOWS + 10 {
            remember_window(&format!("op-bound-{i}"), "w-bound");
        }
        assert_eq!(window_of_op("op-bound-0"), None, "the oldest is forgotten");
        assert_eq!(
            window_of_op(&format!("op-bound-{}", MAX_OP_WINDOWS + 9)).as_deref(),
            Some("w-bound")
        );
        assert!(crate::sync::lock(&OP_WINDOWS).len() <= MAX_OP_WINDOWS);
    }

    #[test]
    fn query_text_and_paths_never_reach_the_log_in_normal_mode() {
        let _g = test_capture();
        crate::activity::set_config(crate::activity::ActivitySettings::default());
        let app = crate::test_support::test_app_with_commands(None);
        let ask = |cmd: &str, body: serde_json::Value| crate::ask::ask(&app, crate::windows::MAIN, cmd, body, Some("op-q"));
        let query = serde_json::json!({ "request": { "query": { "text": "alice-secret-term", "ql": "user = \"alice-secret-term\"" } } });
        assert!(ask("run_query", query).is_ok());
        let refused = ask(
            "open_paths",
            serde_json::json!({ "paths": ["/Users/alice-secret-term/logs/app.log"] }),
        );
        assert!(refused.is_err(), "nobody chose that file: {refused:?}");
        let all = captured();
        assert!(!all.is_empty(), "the log was looked at");
        let leaked: Vec<&Captured> = all
            .iter()
            .filter(|c| c.message.contains("alice-secret-term") || c.props.values().any(|v| v.contains("alice-secret-term")))
            .collect();
        assert!(leaked.is_empty(), "leaked: {leaked:?}");
    }
}

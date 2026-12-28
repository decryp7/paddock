//! What a session of Claude Code says about itself (<https://code.claude.com/docs/en/hooks>, "Stop input", read on 29 December 2026).
//!
//! The input of a hook also holds the last answer, the texts of the tasks and the place of the conversation. None of them is read, and an
//! error names the field and never what stood in it.

use devkit_next::{Fact, Session, TurnEnd};
use serde_json::Value;

/// The kinds of task that are somebody at work.
const HELPERS: [&str; 4] = ["subagent", "teammate", "workflow", "cloud session"];
/// Those that are a program or a wait. A command in a checkout is seen there.
const PROGRAMS: [&str; 3] = ["shell", "monitor", "MCP task"];

/// The input of the hook `Stop`: which session ended a turn, and how many helpers worked then.
///
/// # Errors
/// What is missing or has another form.
pub fn stopped(input: &str, at: i64) -> Result<(String, TurnEnd), String> {
    let input: Value =
        serde_json::from_str(input).map_err(|e| format!("the input is not JSON: {:?} at line {}", e.classify(), e.line()))?;
    if input["hook_event_name"] != "Stop" {
        return Err("`hook_event_name` is not Stop".into());
    }
    let session = input["session_id"].as_str().filter(|id| !id.is_empty());
    let session = session.ok_or("`session_id` is not a text")?.to_string();
    let helpers = helpers(&input["background_tasks"]);
    Ok((session, TurnEnd { at, helpers }))
}

/// The list is missing when the harness could not reach it, and a kind of task that is new here may be a helper.
fn helpers(tasks: &Value) -> Fact<usize> {
    let Some(tasks) = tasks.as_array() else {
        // says-none: the reason why it is not known.
        return Fact::NotKnown("the session gave no list of its tasks");
    };
    let mut count = 0;
    for task in tasks {
        match task["type"].as_str() {
            Some(kind) if HELPERS.contains(&kind) => count += 1,
            Some(kind) if PROGRAMS.contains(&kind) => {}
            _ => return Fact::NotKnown("the session has a task of a kind that nobody here knows"),
        }
    }
    Fact::Is(count)
}

/// A session, from what its last `Stop` said and what `claude agents --json` prints now.
pub struct Claude<'a> {
    /// Its number.
    pub session: &'a str,
    /// The end of its last turn.
    pub end: Fact<TurnEnd>,
    /// The list of the sessions, or why there is none.
    pub list: Result<&'a str, &'static str>,
}

impl Session for Claude<'_> {
    fn turn_end(&self) -> Fact<TurnEnd> {
        self.end.clone()
    }

    /// `busy` also stands there while only helpers work, which is why this is asked only when there were none.
    fn turn_runs(&self) -> Fact<bool> {
        let list = match self.list {
            Ok(list) => serde_json::from_str::<Value>(list),
            Err(why) => return Fact::NotKnown(why),
        };
        // conformance: dropped-error — it is said as not known; the parser's words could repeat what stands in the list
        let Ok(Value::Array(list)) = list else {
            return Fact::NotKnown("the list of the sessions can't be read");
        };
        let Some(mine) = list.iter().find(|s| s["sessionId"] == self.session) else {
            return Fact::NotKnown("the session is not in the list of the sessions");
        };
        match mine["status"].as_str() {
            Some("idle") => Fact::Is(false),
            // It waits for an answer of the person, in the middle of a turn.
            Some("busy" | "waiting") => Fact::Is(true),
            _ => Fact::NotKnown("the session has a status that nobody here knows"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devkit_next::helpers as working;

    const SECRET: &str = "seven-bells-and-a-gale";

    /// The example of the official page, with other tasks.
    fn stop(tasks: &str) -> String {
        format!(
            r#"{{"session_id": "abc123", "transcript_path": "{SECRET}", "cwd": "/Users/...", "permission_mode": "default",
            "hook_event_name": "Stop", "stop_hook_active": true, "last_assistant_message": "{SECRET}", "background_tasks": {tasks},
            "session_crons": [{{"id": "cron-001", "schedule": "0 9 * * 1-5", "recurring": true, "prompt": "{SECRET}"}}]}}"#
        )
    }

    fn task(kind: &str) -> String {
        format!(r#"{{"id": "task-001", "type": "{kind}", "status": "running", "description": "{SECRET}"}}"#)
    }

    #[test]
    fn helpers_are_counted_and_programs_are_not() {
        let rows = [
            (vec![], Some(0)),
            (vec!["shell", "monitor", "MCP task"], Some(0)),
            (vec!["subagent", "shell", "subagent"], Some(2)),
            (vec!["teammate", "workflow", "cloud session"], Some(3)),
            (vec!["subagent", "local_dream"], None),
        ];
        for (kinds, expected) in rows {
            let tasks: Vec<String> = kinds.iter().map(|k| task(k)).collect();
            let (session, end) = stopped(&stop(&format!("[{}]", tasks.join(","))), 7).unwrap();
            assert_eq!((session.as_str(), end.at), ("abc123", 7));
            assert_eq!(end.helpers.is().copied(), expected, "{kinds:?}");
            assert_eq!(end.helpers.not_known().is_some(), expected.is_none(), "{kinds:?}");
            assert!(!format!("{end:?}").contains(SECRET));
        }
        for lost in ["null", "{}", r#"[{"id": "t"}]"#] {
            let (_, end) = stopped(&stop(lost), 7).unwrap();
            assert!(end.helpers.not_known().is_some(), "{lost}");
        }
    }

    #[test]
    fn another_input_is_refused_and_its_words_are_not_repeated() {
        let whole = stop("[]");
        let rows = [
            (whole.replace("Stop\"", "SubagentStop\""), "hook_event_name"),
            (whole.replace("\"abc123\"", "7"), "session_id"),
            (whole.replace("abc123", ""), "session_id"),
            (whole.replace("}]}", "}]"), "not JSON"),
            (String::new(), "not JSON"),
        ];
        for (input, expected) in rows {
            let why = stopped(&input, 7).unwrap_err();
            assert!(why.contains(expected) && !why.contains(SECRET), "{why}");
        }
        let odd = paddock_testkit::never_panics(&paddock_testkit::corpus(whole.as_bytes()), |t| {
            let said = stopped(&String::from_utf8_lossy(t), 7);
            assert!(!format!("{said:?}").contains(SECRET));
        });
        assert!(odd.is_empty());
    }

    #[test]
    fn only_an_idle_session_has_no_turn() {
        let list = |status: &str| {
            format!(
                r#"[{{"pid": 1, "sessionId": "other", "status": "idle"}}, {{"pid": 2, "kind": "interactive", "sessionId": "abc123", "status": {status}}}]"#
            )
        };
        let none = || {
            Fact::Is(TurnEnd {
                at: 100,
                helpers: Fact::Is(0),
            })
        };
        let rows: [(String, Option<usize>); 6] = [
            (list(r#""idle""#), Some(0)),
            (list(r#""busy""#), None),
            (list(r#""waiting""#), None),
            (list(r#""asleep""#), None),
            (list("null"), None),
            ("no list".into(), None),
        ];
        for (text, expected) in rows {
            let one = Claude {
                session: "abc123",
                end: none(),
                list: Ok(&text),
            };
            let said = working(&one, 100);
            assert_eq!(said.is().copied(), expected, "{text}");
            assert_eq!(said.not_known().is_some(), expected.is_none(), "{text}");
        }
        let whole = list(r#""idle""#);
        for (session, list) in [("gone", Ok(whole.as_str())), ("abc123", Err("claude didn't answer"))] {
            let one = Claude {
                session,
                end: none(),
                list,
            };
            assert!(working(&one, 100).not_known().is_some(), "{session}");
        }
    }
}

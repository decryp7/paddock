//! The PreToolUse input of Claude Code (<https://code.claude.com/docs/en/hooks>), parsed once at the edge.

use serde_json::Value;

/// The tools of Claude Code that change the file they name.
pub(super) const FILE_TOOLS: &[&str] = &["Write", "Edit", "MultiEdit", "NotebookEdit"];

/// A tool call as the hook sees it. Only the fields the rules use are kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCall {
    /// `Bash`, `Edit`, `Write`, `mcp__serena__...`.
    pub tool_name: String,
    /// `tool_input.command`: always there for `Bash`, and for a `Monitor` that watches a command.
    pub command: Option<String>,
    /// `tool_input.file_path` (or `notebook_path`): always there for a tool that changes a file.
    pub file_path: Option<String>,
    /// The caller's working directory.
    pub cwd: Option<String>,
    /// Present inside a subagent.
    pub agent_id: Option<String>,
    /// The role of that subagent.
    pub agent_type: Option<String>,
}

impl ToolCall {
    /// Parses the input text. A tool that a rule judges has what is judged; without it, or with something else in its place, the call is not
    /// one that this program knows. The error names the cause and never contains the input.
    pub fn parse(text: &str) -> Result<ToolCall, String> {
        let v: Value = serde_json::from_str(text)
            .map_err(|e| format!("not JSON: {:?} at line {}", e.classify(), e.line()))?;
        let obj = v.as_object().ok_or("not a JSON object")?;
        let tool_name = obj
            .get("tool_name")
            .and_then(Value::as_str)
            .ok_or("no tool_name")?
            .to_string();
        let input = obj
            .get("tool_input")
            .and_then(Value::as_object)
            .ok_or("no tool_input")?;
        let s = |m: &serde_json::Map<String, Value>, k: &str| match m.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(format!("its `{k}` is not text")),
        };
        let command = s(input, "command")?;
        let file_path = s(input, "file_path")?.or(s(input, "notebook_path")?);
        if tool_name == "Bash" && command.is_none() {
            return Err("a Bash call without its `command`".into());
        }
        if FILE_TOOLS.contains(&tool_name.as_str()) && file_path.is_none() {
            return Err(format!("a {tool_name} call without the path of its file"));
        }
        Ok(ToolCall {
            tool_name,
            command,
            file_path,
            cwd: s(obj, "cwd")?,
            agent_id: s(obj, "agent_id")?,
            agent_type: s(obj, "agent_type")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bash_call_keeps_its_fields() {
        let c = ToolCall::parse(
            r#"{"session_id":"s","cwd":"/w","hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"ls"},"agent_id":"a1","agent_type":"scout"}"#,
        )
        .unwrap();
        assert_eq!(c.tool_name, "Bash");
        assert_eq!(c.command.as_deref(), Some("ls"));
        assert_eq!(
            (
                c.cwd.as_deref(),
                c.agent_id.as_deref(),
                c.agent_type.as_deref()
            ),
            (Some("/w"), Some("a1"), Some("scout"))
        );
    }

    #[test]
    fn an_edit_call_gives_its_path_and_a_notebook_its_own() {
        let c =
            ToolCall::parse(r#"{"tool_name":"Edit","tool_input":{"file_path":"/a/b"}}"#).unwrap();
        assert_eq!(c.file_path.as_deref(), Some("/a/b"));
        let n = ToolCall::parse(
            r#"{"tool_name":"NotebookEdit","tool_input":{"notebook_path":"/n.ipynb"}}"#,
        )
        .unwrap();
        assert_eq!(n.file_path.as_deref(), Some("/n.ipynb"));
    }

    #[test]
    fn a_tool_that_is_judged_has_what_is_judged() {
        for (call, cause) in [
            (
                r#"{"tool_name":"Bash","tool_input":{}}"#,
                "without its `command`",
            ),
            (
                r#"{"tool_name":"Bash","tool_input":{"command":null}}"#,
                "without its `command`",
            ),
            (
                r#"{"tool_name":"Bash","tool_input":{"command":["ls"]}}"#,
                "`command` is not text",
            ),
            (
                r#"{"tool_name":"Monitor","tool_input":{"command":["ls"]}}"#,
                "`command` is not text",
            ),
            (
                r#"{"tool_name":"Write","tool_input":{"content":"x"}}"#,
                "without the path",
            ),
            (
                r#"{"tool_name":"Edit","tool_input":{"file_path":5}}"#,
                "`file_path` is not text",
            ),
            (
                r#"{"tool_name":"NotebookEdit","tool_input":{}}"#,
                "without the path",
            ),
            (
                r#"{"tool_name":"Bash","agent_id":7,"tool_input":{"command":"ls"}}"#,
                "`agent_id` is not text",
            ),
        ] {
            let why = ToolCall::parse(call).unwrap_err();
            assert!(why.contains(cause), "{call}: {why}");
        }
        // A Monitor that watches a socket runs no command, and no rule asks about other tools.
        for call in [
            r#"{"tool_name":"Monitor","tool_input":{"description":"a socket"}}"#,
            r#"{"tool_name":"Read","tool_input":{}}"#,
        ] {
            assert!(ToolCall::parse(call).is_ok(), "{call}");
        }
    }

    #[test]
    fn malformed_input_is_an_error_that_does_not_echo_it() {
        for bad in [
            "",
            "not json",
            "[]",
            "{}",
            r#"{"tool_name":"Bash"}"#,
            r#"{"tool_name":1,"tool_input":{}}"#,
            r#"{"tool_input":{}}"#,
        ] {
            let e = ToolCall::parse(bad).unwrap_err();
            assert!(!e.is_empty());
            if !bad.is_empty() {
                assert!(!e.contains(bad), "{e}");
            }
        }
    }
}

//! The answer of a rule: a refusal with the reason the agent reads.

use serde_json::{Value, json};

/// A refusal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Denial {
    /// The id of the rule that refused (`no-pgrep-wait`).
    pub rule: String,
    /// What the agent reads: the cause and the next step (ER-27).
    pub reason: String,
}

impl Denial {
    /// What the agent reads: first one line that says the whole command was refused (a refusal of one part stops the parts before
    /// it too, so an edit chained before a blocked `git commit` never ran), then how to split the command, then the rule's reason.
    pub fn message(&self) -> String {
        format!(
            "BLOCKED: nothing in this command ran (not even the parts before the part that rule `{}` refused).\n\
             If you chained steps, run each in its own call (edits first, then the rest); use `git -C <path> <command>` instead of \
             `cd <path> && git <command>`.\n{}",
            self.rule, self.reason
        )
    }

    /// The decision object of Claude Code's PreToolUse hook output.
    pub fn value(&self) -> Value {
        json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": self.message(),
        }})
    }

    /// [`Denial::value`] as one line of JSON.
    pub fn json(&self) -> String {
        self.value().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_refusal_is_the_documented_object() {
        let d = Denial {
            rule: "r".into(),
            reason: "because".into(),
        };
        let v: Value = serde_json::from_str(&d.json()).unwrap();
        assert_eq!(v["hookSpecificOutput"]["hookEventName"], "PreToolUse");
        assert_eq!(v["hookSpecificOutput"]["permissionDecision"], "deny");
        let msg = v["hookSpecificOutput"]["permissionDecisionReason"]
            .as_str()
            .unwrap();
        assert!(
            msg.starts_with("BLOCKED: nothing in this command ran (not even the parts before"),
            "{msg}"
        );
        assert!(
            msg.contains("git -C <path>") && msg.contains("own call") && msg.ends_with("because"),
            "{msg}"
        );
        assert!(!d.json().contains('\n'));
    }
}

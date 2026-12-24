//! What nobody may push for a coding agent: the one list, asked twice. [`super::no_push_harm`] reads the words of a typed `git push`; a project's own
//! pre-push hook looks at the commits and also sees a push that a script starts.

/// What a push would do to a branch or tag that others use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Harm {
    /// It replaces commits.
    Force,
    /// It deletes the branch or tag.
    Delete,
}

impl Harm {
    /// The rule that forbids it.
    pub fn rule(self) -> &'static str {
        match self {
            Harm::Force => "no-force-push",
            Harm::Delete => "no-remote-delete",
        }
    }

    /// Why.
    pub fn reason(self) -> &'static str {
        match self {
            Harm::Force => "A force push replaces commits that others may already have.",
            Harm::Delete => {
                "This deletes a branch or tag on the server; what only it holds is gone for everybody."
            }
        }
    }
}

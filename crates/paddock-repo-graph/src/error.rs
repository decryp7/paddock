/// Why reading the repository failed. Messages say what to do next.
#[derive(Debug)]
pub enum GraphError {
    /// A file could not be read.
    Read {
        /// The repository-relative path.
        path: String,
        /// Why.
        reason: String,
    },
    /// A file is not what its name says (JSON that does not parse).
    Parse {
        /// The repository-relative path.
        path: String,
        /// Why.
        reason: String,
    },
    /// `cargo metadata` failed for a workspace.
    Metadata {
        /// The workspace manifest.
        manifest: String,
        /// The last lines of cargo's complaint.
        reason: String,
    },
    /// The model of the repository has a hole: a text in it says something that its reader can't follow.
    Model(String),
    /// Several of them at once, in the order they were asked.
    Several(Vec<GraphError>),
    /// A history query (git) failed.
    History(String),
    /// A `--files` plan names a committed path whose reach can only be read from a commit range (a workflow, action or traced
    /// script): files mode compares HEAD with the working tree and sees no change in it, so it would have to answer "everything".
    CommittedPath {
        /// The repository-relative path.
        path: String,
    },
}

impl GraphError {
    /// The file that the error is about; of several the first one's.
    pub(crate) fn file(&self) -> Option<&str> {
        match self {
            GraphError::Read { path, .. }
            | GraphError::Parse { path, .. }
            | GraphError::CommittedPath { path } => Some(path),
            GraphError::Metadata { manifest, .. } => Some(manifest),
            GraphError::Several(all) => all.iter().find_map(GraphError::file),
            GraphError::Model(_) | GraphError::History(_) => None,
        }
    }

    /// One error for all of `errors`, `None` when there is none.
    pub(crate) fn of_all(mut errors: Vec<GraphError>) -> Option<GraphError> {
        match errors.len() {
            0 => None,
            1 => errors.pop(),
            _ => Some(GraphError::Several(errors)),
        }
    }
}

impl std::fmt::Display for GraphError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GraphError::Read { path, reason } => write!(
                f,
                "{path} could not be read: {reason}. Check that the file is tracked and readable."
            ),
            GraphError::Parse { path, reason } => {
                write!(f, "{path} is not valid: {reason}. Fix the file.")
            }
            GraphError::Metadata { manifest, reason } => {
                write!(
                    f,
                    "cargo metadata failed for {manifest}: {reason}. Run it there to see the whole message."
                )
            }
            GraphError::Model(reason) => write!(
                f,
                "the repository model could not be read: {reason}. Repair what it names, then plan again."
            ),
            GraphError::Several(all) => {
                let all: Vec<String> = all.iter().map(ToString::to_string).collect();
                f.write_str(&all.join("\n"))
            }
            GraphError::History(reason) => write!(
                f,
                "{reason}. Check that this is a git repository and the revisions exist."
            ),
            GraphError::CommittedPath { path } => write!(
                f,
                "{path} is committed; plan it with a base, e.g. ./dev plan <base> (--files plans uncommitted files only)."
            ),
        }
    }
}

impl std::error::Error for GraphError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_error_names_the_next_step() {
        let read = GraphError::Read {
            path: "a".into(),
            reason: "gone".into(),
        }
        .to_string();
        assert!(read.contains("a") && read.contains("gone") && read.contains("tracked"));
        assert!(
            GraphError::History("git failed".into())
                .to_string()
                .contains("git repository")
        );
        let model = GraphError::Model("c.rs: odd".into()).to_string();
        assert!(
            model.contains("c.rs: odd. Repair") && !model.contains("tracked"),
            "{model}"
        );
        let committed = GraphError::CommittedPath { path: "a".into() }.to_string();
        assert!(committed.contains("a is committed") && committed.contains("./dev plan <base>"));
    }
}

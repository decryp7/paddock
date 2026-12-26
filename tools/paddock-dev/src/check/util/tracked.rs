//! The tracked files of a checkout, read through git, for the checks that judge the index (C57, C112; coordinator after port batch 1,
//! ER-33). A git that fails inside a checkout is a check that could not look: `not measured`, never "nothing to check". Only a folder
//! with no `.git` at or above it (an export) has nothing to check. The ported checks answered `not applicable` on any git failure (the
//! JavaScript twins' `catch { return [] }`), so an unreadable index read as a clean run.

use crate::check::CheckOutput;
use crate::check::baseline;
use crate::check::record::Precondition;
use paddock_env::{There, there};
use std::path::Path;

/// `git args` in `root` (a work tree): its standard output, or the [`CheckOutput`] the check returns instead: `not applicable` for an
/// export, `not measured` (precondition unmet, which the host reports as an unwaivable error) for a git that failed in a checkout.
pub fn git_listing(root: &Path, args: &[&str]) -> Result<String, CheckOutput> {
    // A `.git` that cannot be looked at is there or not: git, asked below, says which, and why it cannot tell.
    let checkout = root.ancestors().any(|d| !matches!(there(d.join(".git").metadata()), There::No));
    if !checkout {
        return Err(CheckOutput::not_applicable("not a git checkout (an export): nothing to check"));
    }
    baseline::git(root, &["rev-parse", "--show-toplevel"])
        .and_then(|_| baseline::git(root, args))
        .map_err(|(line, stderr)| not_measured(&line, &stderr))
}

/// The output of a check that could not read the index.
fn not_measured(line: &str, stderr: &str) -> CheckOutput {
    let first = stderr.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("no message");
    CheckOutput {
        findings: Vec::new(),
        probes: 0,
        completed: false,
        precondition: Precondition {
            met: false,
            detail: format!(
                "{line} failed inside a git checkout ({first}): the tracked files could not be listed. Next: run `git status` there and repair the repository"
            ),
        },
    }
}

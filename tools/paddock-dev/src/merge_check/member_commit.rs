//! The one answer to "which commit is this member branch?" (user decision 364, 2026-12-10; ER-22, ER-33): `merge member`,
//! `merge sync-member` and `merge ready-check` read a member's commit here and nowhere else.
//!
//! The answer is origin's pushed head, `refs/remotes/origin/<name>`, never a local branch of the same name: a local copy can be stale.
//! The failure it prevents: in trains bh and bi `merge ready-check` measured the main checkout's local `chore/gates-review-deletions`
//! (e88784ad7, two days behind origin's a4fbfd272) and reported a conflict that origin's head does not have. A local branch that differs
//! from origin's is named with both commits and the fix; a name with no pushed copy is not measured, never guessed (ER-33).
//!
//! A ref given explicitly as a scratch ref (`sync/<member>/<sha>`, `trial/...`) or a commit id stays as given: it names one commit already.

use std::collections::HashMap;

/// The member's commit, and what the reader should know about the name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// The full commit id that is measured or merged.
    pub sha: String,
    /// The ref it was read from (`refs/remotes/origin/<name>`, or the explicit ref as given).
    pub from: String,
    /// A local branch of the same name that differs from origin's head: one line naming both commits and the fix. `None` when there is none.
    pub stale_local: Option<String>,
}

/// Why a name has no commit to measure: one line, with the next step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unresolved(pub String);

impl std::fmt::Display for Unresolved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Every branch and remote-tracking ref of the clone with its commit: one `git for-each-ref` for all names (rule 85).
pub fn read_refs(git: &crate::git::Git) -> Result<HashMap<String, String>, String> {
    let listing = git
        .text(&["for-each-ref", "--format=%(refname) %(objectname)", "refs/heads", "refs/remotes"])
        .map_err(|e| e.to_string())?;
    Ok(listing
        .lines()
        .filter_map(|l| l.split_once(' '))
        .map(|(r, s)| (r.to_string(), s.trim().to_string()))
        .collect())
}

/// Whether `name` is an explicit scratch ref that names its own commit: `sync/<member>/<sha>` or a `trial/` ref (with or without
/// `origin/`).
fn explicit_ref(name: &str) -> bool {
    let n = name.strip_prefix("origin/").unwrap_or(name);
    crate::trailers::split_sync_ref(n).is_some() || n.starts_with("trial/")
}

/// Whether `name` is a commit id (7 to 40 hex digits).
fn commit_id(name: &str) -> bool {
    (7..=40).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The commit of member `name` among `refs` (what [`read_refs`] read). `name` may carry `origin/`.
pub fn resolve_in(refs: &HashMap<String, String>, name: &str) -> Result<Resolved, Unresolved> {
    let bare = name.strip_prefix("origin/").unwrap_or(name);
    if explicit_ref(name) {
        // As given: the ref names one commit; the remote's copy first (the integrator pushes it), else the clone's own.
        return [format!("refs/remotes/origin/{bare}"), format!("refs/heads/{bare}")]
            .into_iter()
            .find_map(|r| refs.get(&r).map(|s| (r, s.clone())))
            .map(|(from, sha)| Resolved {
                sha,
                from,
                stale_local: None,
            })
            .ok_or_else(|| {
                Unresolved(format!(
                    "no ref named {bare} (neither origin's nor this clone's). Next step: run `git fetch origin` and give a ref that exists"
                ))
            });
    }
    let origin = format!("refs/remotes/origin/{bare}");
    let Some(sha) = refs.get(&origin).cloned() else {
        return Err(Unresolved(format!(
            "{bare} has no pushed copy (no refs/remotes/origin/{bare}): the member's commit is origin's head, never a local branch. Next step: push the branch and run `git fetch origin`{}",
            if commit_id(bare) {
                "; a commit id is not a member branch"
            } else {
                ""
            }
        )));
    };
    let stale_local = refs
        .get(&format!("refs/heads/{bare}"))
        .filter(|local| **local != sha)
        .map(|local| {
            format!(
                "the local branch {bare} is at {}, origin's is at {}: measured origin's. Fix the local copy: `git branch -f {bare} origin/{bare}` (or delete it: `git branch -D {bare}`)",
                crate::git::short(local),
                crate::git::short(&sha)
            )
        });
    Ok(Resolved {
        sha,
        from: origin,
        stale_local,
    })
}

/// [`resolve_in`] for one name: reads the refs, then resolves.
pub fn resolve(git: &crate::git::Git, name: &str) -> Result<Resolved, Unresolved> {
    let refs = read_refs(git).map_err(|e| {
        Unresolved(format!(
            "the refs of this clone could not be read ({e}). Next step: run `git status`"
        ))
    })?;
    resolve_in(&refs, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refs(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(r, s)| ((*r).to_string(), (*s).to_string())).collect()
    }

    const OLD: &str = "e88784ad7e88784ad7e88784ad7e88784ad7e887";
    const NEW: &str = "a4fbfd272a4fbfd272a4fbfd272a4fbfd272a4fb";

    /// Decision 364: origin's head, never the local branch; a local copy that differs is named with both commits and the fix.
    #[test]
    fn a_member_is_origins_head_and_a_differing_local_branch_is_named_with_the_fix() {
        let r = refs(&[("refs/heads/chore/x", OLD), ("refs/remotes/origin/chore/x", NEW)]);
        for name in ["chore/x", "origin/chore/x"] {
            let got = resolve_in(&r, name).unwrap();
            assert_eq!(got.sha, NEW, "{name}");
            let line = got.stale_local.unwrap();
            assert!(
                line.contains("e88784ad7") && line.contains("a4fbfd272") && line.contains("git branch -f chore/x origin/chore/x"),
                "{line}"
            );
        }
        // Control: a local branch at origin's head is no news.
        let same = refs(&[("refs/heads/chore/x", NEW), ("refs/remotes/origin/chore/x", NEW)]);
        assert_eq!(resolve_in(&same, "chore/x").unwrap().stale_local, None);
    }

    /// ER-33: a name with no pushed copy is not measured, naming the name; a local branch alone is never used.
    #[test]
    fn a_name_with_no_pushed_copy_is_unresolved_even_when_a_local_branch_exists() {
        let r = refs(&[("refs/heads/feat/only-local", OLD)]);
        let why = resolve_in(&r, "feat/only-local").unwrap_err().0;
        assert!(why.contains("feat/only-local has no pushed copy"), "{why}");
    }

    /// An explicit scratch ref stays as given: origin's copy, else the clone's own.
    #[test]
    fn an_explicit_sync_or_trial_ref_stays_as_given() {
        let sync = "sync/feat/x/012345678";
        let r = refs(&[(&format!("refs/heads/{sync}"), OLD)]);
        assert_eq!(resolve_in(&r, sync).unwrap().sha, OLD);
        let r = refs(&[("refs/remotes/origin/trial/feat/x", NEW)]);
        assert_eq!(resolve_in(&r, "trial/feat/x").unwrap().sha, NEW);
        assert!(resolve_in(&HashMap::new(), sync).is_err());
    }

    /// ER-22: the three tools read a member's commit only here. Each names this module, and none keeps its own lookup of a member branch
    /// (a `refs/heads/{...}` or `origin/{...}` name built for a member, or its own `fn resolve`). Removing the resolver from any of them, or
    /// adding a second lookup, fails here.
    #[test]
    fn the_three_tools_resolve_a_member_only_through_this_module() {
        let tools = [
            ("merge member", include_str!("member.rs").to_string()),
            ("merge sync-member", include_str!("sync_member.rs").to_string()),
            // ready-check is one folder: its command, branch and claim steps are files of their own.
            (
                "merge ready-check",
                [
                    include_str!("ready_check/mod.rs"),
                    include_str!("ready_check/branch.rs"),
                    include_str!("ready_check/claim.rs"),
                    include_str!("ready_check/command.rs"),
                    include_str!("ready_check/report.rs"),
                    include_str!("ready_check/trials.rs"),
                ]
                .join("\n"),
            ),
        ];
        for (tool, src) in tools {
            // Only the code: the test items build their own fixtures (read item by item, rule NEW-test-items-by-item).
            let code = &crate::check::lex::rust::production_lines(&src).join("\n");
            assert!(
                code.contains("member_commit::resolve"),
                "{tool} does not read the member's commit through member_commit"
            );
            for own in [
                "fn resolve(",
                "fn resolve<",
                "format!(\"origin/{member}\")",
                "format!(\"refs/heads/{name}\")",
                "format!(\"refs/remotes/origin/{name}\")",
            ] {
                assert!(!code.contains(own), "{tool} keeps its own lookup of a member: `{own}`");
            }
        }
    }
}

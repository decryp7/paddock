//! C57: no tracked file is a symlink (git mode 120000), except those on [`ALLOWED_SYMLINKS`] (empty today). A symlink in the tree points
//! at a path of one machine: it breaks on a clean runner and on Windows checkouts. The case that prompted it: the root `.gitignore`
//! entry `node_modules/` cannot match a symlink, so a `node_modules` link was committed (83d6437fe).
//!
//! Reads `git ls-files -s -- .` in the checked root (the repository or a folder inside it); a submodule (mode 160000) is not a symlink;
//! git failing (not a checkout, an export) is "not measured" with the cause (ER-33; the JavaScript said not applicable). A tree of memory (the check's own control) has no git index: the text of
//! [`INDEX_STAND_IN`] is its `git ls-files -s` listing.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C57-tracked-symlinks.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c57-*.json` and `tests/it/check_c57.rs` holds this check to them.

use super::baseline;
use super::finding::Finding;
use super::jsre::is_js_space;
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx};

/// Tracked paths that may be symlinks (exact paths, relative to the checked root). Keep empty unless a link is needed.
pub const ALLOWED_SYMLINKS: [&str; 0] = [];

/// A tree of memory's stand-in for git's index: the `git ls-files -s` text of the control tree.
pub const INDEX_STAND_IN: &str = "git-ls-files-stage.txt";

const FIX: &str = "Remove it from git (`git rm --cached`), ignore it without a trailing slash (`node_modules`, not `node_modules/`), or add it to ALLOWED_SYMLINKS in C57 with the reason.";

/// Paths of the symlinks in `git ls-files -s` output (mode 120000), unless `allowed`.
pub fn tracked_symlinks(ls_files_stage: &str, allowed: &[&str]) -> Vec<String> {
    ls_files_stage
        .split('\n')
        .filter_map(|l| {
            let rest = l.strip_prefix("120000 ")?;
            let (object, rest) = rest.split_once(' ')?;
            let (stage, path) = rest.split_once('\t')?;
            let ok = !object.is_empty()
                && !object.chars().any(is_js_space)
                && stage.len() == 1
                && stage.chars().all(|c| c.is_ascii_digit())
                && !path.is_empty()
                && !path.contains(['\r', '\u{2028}', '\u{2029}']);
            ok.then(|| path.to_string())
        })
        .filter(|p| !allowed.contains(&p.as_str()))
        .collect()
}

/// The check.
pub struct C57;

impl Check for C57 {
    fn id(&self) -> &'static str {
        "C57"
    }

    fn rule(&self) -> u32 {
        40
    }

    fn title(&self) -> &'static str {
        "No tracked file is a symlink"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn control(&self) -> Control {
        Control {
            files: vec![(
                INDEX_STAND_IN,
                "100644 aaaa 0\ta.txt\n120000 bbbb 0\tnode_modules\n100755 cccc 0\trun.sh\n160000 eeee 0\tvendor/sub\n",
            )],
            expect: vec![("node_modules", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let listing = if ctx.is_in_memory() {
            ctx.read(INDEX_STAND_IN).map(|t| t.to_string()).unwrap_or_default()
        } else {
            // The repository may sit above the checked root (an app folder): `-- .` lists only the tracked files below it.
            let root = ctx.root();
            if let Err((cmd, why)) = baseline::git(root, &["rev-parse", "--show-toplevel"]) {
                return CheckOutput::git_failed(&cmd, &why);
            }
            match baseline::git(root, &["ls-files", "-s", "--", "."]) {
                Ok(t) => t,
                Err((cmd, why)) => return CheckOutput::git_failed(&cmd, &why),
            }
        };
        let findings = tracked_symlinks(&listing, &ALLOWED_SYMLINKS)
            .into_iter()
            .map(|p| {
                Finding::error(
                    "C57",
                    40,
                    &p,
                    1,
                    format!("{p} is a tracked symlink (git mode 120000): it points at one machine's path"),
                    FIX,
                )
            })
            .collect();
        CheckOutput {
            findings,
            probes: 1,
            completed: true,
            precondition: Precondition {
                met: true,
                detail: "git ls-files -s read".to_string(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_mode_120000_entries_minus_the_allow_list() {
        let out = "100644 aaaa 0\ta.txt\n120000 bbbb 0\tnode_modules\n100755 cccc 0\trun.sh\n120000 dddd 0\tdocs/x link\n160000 eeee 0\tvendor/sub\n";
        assert_eq!(tracked_symlinks(out, &[]), ["node_modules", "docs/x link"]);
        assert_eq!(tracked_symlinks(out, &["node_modules"]), ["docs/x link"]);
        assert!(tracked_symlinks("", &[]).is_empty());
    }

    #[test]
    fn a_line_of_another_shape_is_not_a_link() {
        assert!(tracked_symlinks("120000 bbbb 10\tx\n120000  0\ty\n120000 b 0\t\n", &[]).is_empty());
    }
}

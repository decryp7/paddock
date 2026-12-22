//! The branches with commits that are not on a base: the one reader, for `./dev branches open` and for the roadmap's warnings.
//! One `git for-each-ref` whatever the number of branches (rule 85).

use crate::git::{Git, GitError};

/// Refs the tools make, never a branch of somebody's work: trains and their sync, trial and throwaway refs.
pub const TOOL_PREFIXES: [&str; 4] = ["train/", "sync/", "trial/", "throwaway/"];
/// The branches of the server, as this clone last saw them.
pub const SERVER: &str = "refs/remotes/origin";
/// The branches of this clone.
pub const LOCAL: &str = "refs/heads";

/// One branch that is not in the base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    /// The full name of the ref.
    pub full: String,
    /// The branch name, without `origin/`.
    pub name: String,
    /// The head commit.
    pub head: String,
    /// The committer date of the head, seconds since the epoch.
    pub date: u64,
}

impl Listed {
    /// Whether a tool made it.
    pub fn of_a_tool(&self) -> bool {
        TOOL_PREFIXES.iter().any(|p| self.name.starts_with(p))
    }
}

/// The branches below `folders` ([`SERVER`], [`LOCAL`]) that are not in `base`.
pub fn not_in(git: &Git<'_>, folders: &[&str], base: &str) -> Result<Vec<Listed>, GitError> {
    let mut args = vec!["for-each-ref"];
    args.extend(folders);
    args.extend(["--no-merged", base, "--format=%(refname)\t%(objectname)\t%(committerdate:unix)"]);
    Ok(parse_listing(&git.text(&args)?))
}

/// Reads the listing: lines of `<full ref name>\t<sha>\t<unix date>`; the server's `HEAD` alias and a line that does not parse are
/// skipped.
pub fn parse_listing(text: &str) -> Vec<Listed> {
    text.lines()
        .filter_map(|l| {
            let mut p = l.split('\t');
            let full = p.next()?.to_string();
            let name = [SERVER, LOCAL]
                .iter()
                .find_map(|f| full.strip_prefix(f)?.strip_prefix('/'))?
                .to_string();
            let head = p.next()?.to_string();
            let date = p.next()?.trim().parse().ok()?;
            (!name.is_empty() && name != "HEAD" && p.next().is_none()).then_some(Listed { full, name, head, date })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_listing_is_read_and_what_is_no_branch_is_left_out() {
        let l = parse_listing(
            "refs/remotes/origin/a\tabc\t100\nrefs/remotes/origin/HEAD\tx\t1\nrefs/remotes/origin/bad\tx\tnot-a-date\n\
             refs/remotes/other/c\tx\t1\nrefs/heads/origin/b\tghi\t200\n",
        );
        assert_eq!(l.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), ["a", "origin/b"]);
        assert_eq!((l[1].full.as_str(), l[1].date), ("refs/heads/origin/b", 200));
        assert!(!l[0].of_a_tool());
        assert!(parse_listing("refs/heads/sync/a/1\tabc\t100\n")[0].of_a_tool());
    }
}

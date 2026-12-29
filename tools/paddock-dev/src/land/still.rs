//! What `./dev land` would still commit on a branch before it starts the counting run: a merge of main, the numbers of its `NEW-` rules and
//! the removal of used-up growth approvals. A run that somebody starts before that tests a commit that never lands (roadmap 1881: run 13046
//! was cancelled after 8 minutes), so `./dev ci dispatch --landing` asks here first.

use crate::check::base_register::register_to_compare;
use crate::check::growth_approval::REGISTER;
use crate::git::{Git, short};
use crate::rules_number::{RULES_FILE, placeholders};
use paddock_approvals::GrowthRecord;
use std::path::Path;

/// The commit of `reference` in the output of `git ls-remote`.
fn listed<'a>(ls_remote: &'a str, reference: &str) -> Option<&'a str> {
    ls_remote.lines().find_map(|l| {
        let (commit, name) = l.split_once('\t')?;
        (name == reference).then_some(commit)
    })
}

/// The growth records in `text`, the register at `rev`; none when that commit has no register.
fn growth_in(text: Option<String>, rev: &str) -> Result<Vec<GrowthRecord>, String> {
    let Some(text) = text else { return Ok(Vec::new()) };
    let gates = paddock_approvals::parse_gates(&text).map_err(|e| format!("{REGISTER} of {}: {e}", short(rev)))?;
    Ok(gates.growth)
}

/// What `./dev land` would still commit on `branch` as origin has it now, one phrase each; empty when the branch would land as it is.
/// `main`: the commit of main it is to land on; without one, origin's main now. `Err`: it is not known, and why.
pub fn still_to_add(root: &Path, branch: &str, main: Option<&str>) -> Result<Vec<String>, String> {
    let git = Git::new(root);
    let (main_ref, branch_ref) = ("refs/heads/main", format!("refs/heads/{branch}"));
    let listing = git.text(&["ls-remote", "origin", main_ref, &branch_ref])?;
    let on_origin = |reference: &str| listed(&listing, reference).ok_or_else(|| format!("origin has no {reference}"));
    let head = on_origin(&branch_ref)?;
    let main = main.map_or_else(|| on_origin(main_ref), Ok)?;
    for commit in [main, head] {
        if !git.has_commit(commit)? {
            return Err(format!("this clone does not have {} yet; run `git fetch origin`", short(commit)));
        }
    }
    let mut to_add = Vec::new();
    if !git.is_ancestor(main, head)?.known()? {
        to_add.push(format!("a merge of main {}", short(main)));
    }
    let rules = git.text_at(head, RULES_FILE)?.unwrap_or_default();
    let unnumbered = placeholders(&rules);
    if !unnumbered.is_empty() {
        to_add.push(format!("a number for each new rule: {}", unnumbered.join(", ")));
    }
    let on_main = growth_in(register_to_compare(root, main)?, main)?;
    let used = paddock_approvals::used_up(&on_main, &growth_in(git.text_at(head, REGISTER)?, head)?);
    if !used.is_empty() {
        let checks: Vec<&str> = used.iter().map(|r| r.check.as_str()).collect();
        to_add.push(format!("the removal of the used-up growth records of {}", checks.join(", ")));
    }
    Ok(to_add)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input_hash::{Exec, Real};

    const RECORD: &str = "\n[[register_growth]]\ncheck = \"C1\"\nby = \"user\"\ndate = \"2026-12-19\"\ncount = 1\ndigest = \"aa\"\n";

    /// A clone whose origin has main with one used growth record, and a branch for each thing that land adds.
    #[test]
    fn each_commit_that_land_would_add_is_named_and_a_branch_that_lands_as_it_is_has_none() {
        let (origin, clone) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let dir = clone.path();
        let git = |args: &[&str]| {
            let mut all = vec!["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"];
            all.extend(args);
            Real.run("git", &all, dir, None).unwrap()
        };
        let commit = |file: &str, text: &str| {
            std::fs::create_dir_all(dir.join("docs")).unwrap();
            std::fs::write(dir.join(file), text).unwrap();
            git(&["add", "-A"]);
            git(&["commit", "-qm", file]);
        };
        Real.run("git", &["init", "-q", "--bare", "-b", "main"], origin.path(), None)
            .unwrap();
        git(&["init", "-q", "-b", "main"]);
        git(&["remote", "add", "origin", &origin.path().display().to_string()]);
        let gates = |records: &str| format!("version = 1\n{records}");
        commit(REGISTER, &gates(""));
        git(&["branch", "behind"]);
        commit(REGISTER, &gates(RECORD));
        git(&["branch", "used"]);
        commit(REGISTER, &gates(""));
        git(&["branch", "ready"]);
        git(&["checkout", "-q", "-b", "rules"]);
        commit(RULES_FILE, "1. **Old.** text\n\nNEW-look-twice. **New.** text\n");
        // Main keeps the record, and the branch `used` that came from it still has it.
        git(&["checkout", "-q", "main"]);
        git(&["reset", "-q", "--hard", "used"]);
        let main = git(&["rev-parse", "main"]).trim().to_string();
        git(&["push", "-q", "origin", "--all"]);

        let ask = |branch: &str, main: Option<&str>| still_to_add(dir, branch, main);
        assert_eq!(ask("ready", None).unwrap(), Vec::<String>::new());
        assert_eq!(ask("behind", None).unwrap(), [format!("a merge of main {}", short(&main))]);
        assert_eq!(ask("rules", None).unwrap(), ["a number for each new rule: NEW-look-twice"]);
        assert_eq!(ask("used", None).unwrap(), ["the removal of the used-up growth records of C1"]);
        // Against the main that land names, a main that has moved since adds nothing.
        let old = git(&["rev-parse", "behind"]).trim().to_string();
        assert_eq!(ask("behind", Some(&old)).unwrap(), Vec::<String>::new());
        // Not known is no "nothing".
        assert!(ask("nobody", None).unwrap_err().contains("origin has no refs/heads/nobody"));
        let far = "1".repeat(40);
        assert!(ask("ready", Some(&far)).unwrap_err().contains("git fetch origin"));
        // Main's register got broken: the one before it says what is used up. That of the branch is read as it is.
        commit(REGISTER, "[[");
        let broken = git(&["rev-parse", "main"]).trim().to_string();
        assert_eq!(
            ask("used", Some(&broken)).unwrap(),
            [
                format!("a merge of main {}", short(&broken)),
                "the removal of the used-up growth records of C1".to_string()
            ]
        );
        // Main's in a form that nobody knows, or no version of it that can be read: not known either.
        commit(REGISTER, "defect = 3\n");
        let odd = git(&["rev-parse", "main"]).trim().to_string();
        assert!(ask("used", Some(&odd)).unwrap_err().contains("is not an array of tables"));
        git(&["checkout", "-q", "--orphan", "never"]);
        commit(REGISTER, "[[");
        let never = git(&["rev-parse", "never"]).trim().to_string();
        assert!(ask("used", Some(&never)).unwrap_err().contains("every version before it"));
        git(&["push", "-q", "origin", &format!("{broken}:refs/heads/broken")]);
        assert!(ask("broken", Some(&broken)).unwrap_err().contains("not valid TOML"));
    }
}

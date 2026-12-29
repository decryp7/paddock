//! The register of gates at the commit that a branch is compared with: the one reader for everybody who asks what was there before (C100, the
//! approvals of growth, a landing). What could not be read is an error and never an empty register, because then a list could grow, and an
//! approval that is used up would count again.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use super::growth_approval::REGISTER;
use crate::git::short;
use crate::input_hash::{Exec, Real};
use std::path::Path;

fn first_line(s: &str) -> &str {
    s.lines().find(|l| !l.trim().is_empty()).unwrap_or("no output").trim()
}

/// The next step where a reader doesn't know the form of the register at the base. The branch's own is read strictly, so the usual way there is
/// a branch whose readers no longer know the form that main has.
pub const BASE_FIX: &str = "When this branch changes the register's form, both its readers, `parse_with` (tools/paddock-dev/src/gates/register.rs) and `paddock_approvals::parse_gates`, have to know the new form and read main's old form too, here or in a landing before this one. When main's own register is wrong, it got there past this check: ask the user.";

/// The register at a revision: `Ok(None)` only when the revision's tree really has no `docs/gates.toml` (it was never made, or deleted).
/// A register the tree lists but whose contents cannot be read (a `blob:none` clone whose remote cannot be reached, a pruned object)
/// is an error naming the object and the next step: unreadable is never "absent" (ER-33).
pub fn register_read(root: &Path, rev: &str) -> Result<Option<String>, String> {
    let listing = Real
        .run("git", &["ls-tree", rev, "--", REGISTER], root, None)
        .map_err(|e| format!("the register at {rev} cannot be listed: {}", first_line(&e.message)))?;
    let Some(entry) = listing.lines().next() else { return Ok(None) };
    // `<mode> blob <object>\t<path>`
    let object = entry.split_whitespace().nth(2).unwrap_or("?");
    Real.run("git", &["show", &format!("{rev}:{REGISTER}")], root, None)
        .map(Some)
        .map_err(|e| {
            format!(
                "the register at {rev} is NOT MEASURED: its file object {object} is missing from this clone and could not be fetched ({}). \
                 Next: run `./dev ci old-versions --base origin/main`, which fetches it when the server answers; `git fsck` names what a damaged clone lacks",
                first_line(&e.message)
            )
        })
}

/// The register to compare with at `rev`; `None` when that commit has none. When its text is no TOML, it is the newest one before it on the
/// first-parent line that is TOML, and a warning names that commit: so a branch that repairs the register can land. Only that is passed over. A
/// register whose entries a reader doesn't know is given as it is, because an older one may lack the very list that must not grow.
///
/// Its limit: a list that shrank in the broken version stands here with its old, longer length, and an approval that only the broken version
/// had counts as unused. The warning says so, and a person compares that by hand.
///
/// # Errors
/// Git can't give the register or its history, or none of its versions is TOML.
pub fn register_to_compare(root: &Path, rev: &str) -> Result<Option<String>, String> {
    let Some(text) = register_read(root, rev)? else { return Ok(None) };
    let Err(why) = text.parse::<toml::Table>() else {
        return Ok(Some(text));
    };
    let broken = format!("{REGISTER} at {} is not valid TOML ({})", short(rev), first_line(&why.to_string()));
    let args = ["log", "--first-parent", "--format=%H", rev, "--", REGISTER];
    let versions = Real
        .run("git", &args, root, None)
        .map_err(|e| format!("{broken}, and its history cannot be read: {}", first_line(&e.message)))?;
    // per-item: it ends at the first version that is TOML, and a broken one hardly ever has a second one before it
    for sha in versions.lines() {
        if let Some(text) = register_read(root, sha)?.filter(|text| text.parse::<toml::Table>().is_ok()) {
            crate::log_text::eline(&format!(
                "::warning::{broken}; compared with the one of {} instead. A list that shrank since then can grow back unseen, and an approval that came since then counts as unused: compare both by hand",
                short(sha)
            ));
            return Ok(Some(text));
        }
    }
    Err(format!("{broken}, and so is every version before it"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log_text::heard;
    use paddock_testkit::git_fixture;

    /// The register's versions, each with a tag; the last commit has none. Built once per machine.
    fn versions(root: &Path) {
        let built = git_fixture::template_with(
            "base-register-versions",
            include_str!("base_register.rs"),
            &[REGISTER],
            |b, _, inputs| {
                let [register] = inputs else { unreachable!() };
                let git = |args: &[&str]| {
                    let me = [
                        "-c",
                        "user.name=t",
                        "-c",
                        "user.email=t@example.invalid",
                        "-c",
                        "commit.gpgsign=false",
                    ];
                    let out = crate::git_env::git().arg("-C").arg(b).args(me).args(args).output().unwrap();
                    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
                };
                git(&["init", "-q", "-b", "main"]);
                git_fixture::lf_only(b);
                std::fs::create_dir_all(b.join("docs")).unwrap();
                for (tag, text) in [
                    ("first", "[["),
                    ("old", "version = 1\n# old\n"),
                    // An entry that no reader knows is not passed over.
                    ("odd", "version = 1\nratchet = 3\n"),
                    ("again", "[["),
                    ("broken", "version = = 1"),
                ] {
                    std::fs::write(b.join(register), text).unwrap();
                    git(&["add", "-A"]);
                    git(&["commit", "-qm", "register"]);
                    git(&["tag", tag]);
                }
                git(&["rm", "-q", register]);
                git(&["commit", "-qm", "gone"]);
            },
        );
        git_fixture::copy_tree(&built, root);
    }

    #[test]
    fn a_register_that_is_no_toml_gives_way_to_the_newest_one_before_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        versions(root);
        let ids = Real.run("git", &["rev-parse", "first", "odd", "broken"], root, None).unwrap();
        let [first, odd, broken] = ids.lines().collect::<Vec<_>>()[..] else {
            panic!("{ids}")
        };
        let why = register_to_compare(root, first).unwrap_err();
        assert!(why.contains("not valid TOML") && why.contains("every version before it"), "{why}");
        let (got, said) = heard(|| register_to_compare(root, broken));
        assert_eq!(got.unwrap().unwrap(), "version = 1\nratchet = 3\n");
        assert!(
            said.starts_with("::warning::") && said.contains(short(odd)) && said.contains(short(broken)),
            "{said}"
        );
        let (got, said) = heard(|| register_to_compare(root, odd));
        assert!(got.unwrap().is_some() && said.is_empty(), "{said}");
        assert_eq!(register_to_compare(root, "HEAD"), Ok(None));
        assert!(register_to_compare(root, "nope").is_err());
    }
}

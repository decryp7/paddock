//! The questions to git that can end in "no" or "none": git's words for them, and the reading of its answer. They stand only here.
//!
//! Git says no with exit 1. Every end but 0 and 1 is no answer: a damaged object, a folder that is no repository, a program that was
//! ended. Here that is an error with git's words, never a "no".
//!
//! A question takes whoever starts git ([`Run`]): the ordinary reader ([`crate::git::Git`]), or a place with a login, a masking, a guard or a
//! test seam of its own.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

/// How git ended by itself, and what it printed.
#[derive(Debug, Clone, Default)]
pub struct Said {
    /// The exit code; `None` when a signal ended it.
    pub code: Option<i32>,
    /// Standard output.
    pub out: String,
    /// Standard error.
    pub err: String,
}

impl Said {
    /// What a git that came to its own end said; a "no" of which a part is missing is refused.
    pub fn of(out: &paddock_proc::Output) -> Result<Said, paddock_proc::Cut> {
        let (printed, err) = crate::git::answer(out)?;
        let code = match out.outcome {
            paddock_proc::Outcome::Exited(end) => end.code(),
            _ => None,
        };
        Ok(Said { code, out: printed, err })
    }
}

/// Starts git with the words it is given. `Err`: it could not be started, or did not come to its own end.
pub type Run<'r> = dyn FnMut(&[&str]) -> Result<Said, String> + 'r;

/// Whether one commit is in the history of another.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum Ancestry {
    /// It is, or it is the same commit.
    Yes,
    /// It is not.
    No,
    /// This clone has no commit of this name, so git cannot say.
    Missing(String),
}

impl Ancestry {
    /// Yes or no, for a caller that cannot go on without the commit.
    pub fn known(self) -> Result<bool, String> {
        match self {
            Ancestry::Yes => Ok(true),
            Ancestry::No => Ok(false),
            Ancestry::Missing(name) => Err(missing(&name)),
        }
    }
}

fn missing(name: &str) -> String {
    format!("this clone has no commit {name} (run `git fetch origin`)")
}

/// Asks git `args`: exit 0 is yes and exit 1 no, both with what it printed.
pub fn yes_no(run: &mut Run<'_>, args: &[&str]) -> Result<(bool, String), String> {
    let said = run(args)?;
    match said.code {
        Some(code @ (0 | 1)) => Ok((code == 0, said.out)),
        _ => Err(no_answer(args, &said)),
    }
}

fn no_answer(args: &[&str], said: &Said) -> String {
    let end = said.code.map_or_else(|| "a signal".to_string(), |code| format!("exit code {code}"));
    let words = match said.err.trim() {
        "" => "it printed nothing",
        words => words,
    };
    format!("git {} ended with {end}: {words}", args.join(" "))
}

/// What git printed for `args`, `None` for its exit 1. A warning beside that exit is no "none": git ignores a ref whose file is damaged.
fn found(run: &mut Run<'_>, args: &[&str]) -> Result<Option<String>, String> {
    let said = run(args)?;
    match (said.code, said.out.trim()) {
        (Some(0), "") => Err(format!("git {} said yes and printed nothing", args.join(" "))),
        (Some(0), value) => Ok(Some(value.to_string())),
        (Some(1), _) if said.err.trim().is_empty() => Ok(None),
        _ => Err(no_answer(args, &said)),
    }
}

/// Refuses the answer of a search (`git grep`) that may lack something. Exit 1 without a line is "nothing found". When git can't read a file it
/// writes why on the error output, leaves the file out and ends with 0 or 1 all the same.
pub fn searched(code: Option<i32>, found_nothing: bool, err: &str) -> Result<(), String> {
    let err = err.trim();
    match code {
        Some(0 | 1) if !err.is_empty() => Err(format!("git could not search everything: {err}")),
        Some(0) => Ok(()),
        Some(1) if found_nothing => Ok(()),
        _ => Err(format!("git grep failed (exit status {code:?}): {err}")),
    }
}

/// Refuses a name that git would read as an option.
fn names(all: &[&str]) -> Result<(), String> {
    match all.iter().find(|name| name.is_empty() || name.starts_with('-')) {
        Some(name) => Err(format!("{name:?} is no name of an object")),
        None => Ok(()),
    }
}

/// What git printed for `args` as an id: 40 or 64 hex digits.
fn found_id(run: &mut Run<'_>, args: &[&str]) -> Result<Option<String>, String> {
    match found(run, args)? {
        Some(id) if !matches!(id.len(), 40 | 64) || !id.bytes().all(|b| b.is_ascii_hexdigit()) => {
            Err(format!("git {} printed {id:?}, which is no id", args.join(" ")))
        }
        id => Ok(id),
    }
}

/// The id of the object that `name` (a ref, a revision, `<revision>:<path>`) names here, or `None` when nothing has this name. A full id
/// is its own answer, there or not: ask for its kind ([`commit`], `<id>^{tree}`). A tree that is missing reads as "no such path".
pub fn id(run: &mut Run<'_>, name: &str) -> Result<Option<String>, String> {
    names(&[name])?;
    let id = found_id(run, &["rev-parse", "--verify", "--quiet", name])?;
    // Of a parent or a path below a ref, "none" says nothing about the ref.
    let reference = name.split_once("^{").map_or(name, |(reference, _)| reference);
    let itself = !reference.contains(['^', '~', ':']) && !reference.contains("@{");
    if id.is_none() && itself && reference.starts_with("refs/") {
        no_such_ref(run, reference)?;
    }
    Ok(id)
}

/// `Ok` when git lists no ref `reference`: `rev-parse` also says "none", without a word, for a ref whose file can't be read.
/// For a ref in a folder that can't be opened both say nothing, so that one still reads as "none".
fn no_such_ref(run: &mut Run<'_>, reference: &str) -> Result<(), String> {
    let args = ["for-each-ref", "--format=%(refname)", reference];
    let said = run(&args)?;
    if said.code != Some(0) || !said.err.trim().is_empty() {
        return Err(no_answer(&args, &said));
    }
    // The pattern also matches the refs below it.
    if said.out.lines().any(|r| r.trim() == reference) {
        return Err(format!(
            "{reference} is there, but this clone does not have what it names (run `git fetch origin`)"
        ));
    }
    Ok(())
}

/// The id of the commit that `name` names here.
pub fn commit(run: &mut Run<'_>, name: &str) -> Result<Option<String>, String> {
    id(run, &format!("{name}^{{commit}}"))
}

/// The id of the commit that `name` names, for a caller that cannot go on without it.
pub fn known_commit(run: &mut Run<'_>, name: &str) -> Result<String, String> {
    commit(run, name)?.ok_or_else(|| missing(name))
}

/// The words of [`is_cut`]: its answer holds for as long as the clone does.
pub(crate) const IS_CUT: [&str; 2] = ["rev-parse", "--is-shallow-repository"];

/// Whether the history of this clone is cut (a shallow clone), so that parents may be missing.
pub fn is_cut(run: &mut Run<'_>) -> Result<bool, String> {
    match found(run, &IS_CUT)?.as_deref() {
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        said => Err(format!("git {} printed {said:?}, which is no answer", IS_CUT.join(" "))),
    }
}

/// `Ok` when this clone has the whole history. In one that is cut, git's "no" can mean "not seen".
fn whole_history(run: &mut Run<'_>) -> Result<(), String> {
    if is_cut(run)? {
        return Err("not known: the history of this clone is cut (run `git fetch --unshallow origin`)".into());
    }
    Ok(())
}

/// Whether `old` is in the history of `new`. In a clone whose history is cut, "no" is an error: the way may lie behind the cut.
pub fn ancestry(run: &mut Run<'_>, old: &str, new: &str) -> Result<Ancestry, String> {
    names(&[old, new])?;
    let args = ["merge-base", "--is-ancestor", old, new];
    let said = run(&args)?;
    match said.code {
        Some(0) => return Ok(Ancestry::Yes),
        Some(1) => return whole_history(run).map(|()| Ancestry::No),
        _ => {}
    }
    // Git ends in the same way for a commit it does not have and for one it cannot read, so it is asked for each.
    for name in [old, new] {
        if commit(run, name)?.is_none() {
            return Ok(Ancestry::Missing(name.to_string()));
        }
    }
    Err(no_answer(&args, &said))
}

/// The best common commit of `a` and `b`, or `None` when their histories have none. A commit this clone lacks is an error, and so is
/// "none" where the history is cut.
pub fn merge_base(run: &mut Run<'_>, a: &str, b: &str) -> Result<Option<String>, String> {
    names(&[a, b])?;
    let base = found_id(run, &["merge-base", a, b])?;
    if base.is_none() {
        whole_history(run)?;
    }
    Ok(base)
}

/// Those of `commits` that are in the history of no other of them.
pub fn independent(run: &mut Run<'_>, commits: &[&str]) -> Result<Vec<String>, String> {
    names(commits)?;
    let args = [&["merge-base", "--independent"], commits].concat();
    let heads = found(run, &args)?.ok_or_else(|| format!("git {} named none", args.join(" ")))?;
    Ok(heads.lines().map(|l| l.trim().to_string()).collect())
}

/// The branch that is checked out, without `refs/heads/`, or `None` for a detached HEAD.
pub fn branch(run: &mut Run<'_>) -> Result<Option<String>, String> {
    let head = found(run, &["symbolic-ref", "--quiet", "HEAD"])?;
    Ok(head.map(|h| h.strip_prefix("refs/heads/").unwrap_or(&h).to_string()))
}

/// The value of the setting `key`, or `None` when nobody set it. `from` narrows where git looks (`--local`), empty for everywhere.
pub fn setting(run: &mut Run<'_>, from: &[&str], key: &str) -> Result<Option<String>, String> {
    names(&[key])?;
    let (set, value) = yes_no(run, &[&["config"], from, &["--get", key]].concat())?;
    Ok(set.then(|| value.trim().to_string()))
}

/// Every value of the setting `key`, one a line; empty when nobody set it.
pub fn settings(run: &mut Run<'_>, from: &[&str], key: &str) -> Result<String, String> {
    names(&[key])?;
    let (_, values) = yes_no(run, &[&["config"], from, &["--get-all", key]].concat())?;
    Ok(values)
}

/// Every setting whose key matches `pattern`, one a line: its key and its value; empty when there is none.
pub fn settings_like(run: &mut Run<'_>, from: &[&str], pattern: &str) -> Result<String, String> {
    names(&[pattern])?;
    let (_, values) = yes_no(run, &[&["config"], from, &["--get-regexp", pattern]].concat())?;
    Ok(values)
}

/// The settings that [`own_settings`] asks for: this repository's tools' own.
const OWN: [&str; 2] = ["devkit", "paddock"];

/// Whether [`own_settings`] has the setting `key`.
pub fn is_own(key: &str) -> bool {
    key.split_once('.')
        .is_some_and(|(section, _)| OWN.iter().any(|own| own.eq_ignore_ascii_case(section)))
}

/// One value of a setting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Value {
    /// The key, its section and its name in small letters.
    pub key: String,
    /// What stands there; empty for a key alone.
    pub value: String,
}

/// Every value of our tools' own settings in one question, in the order in which git reads them.
pub fn own_settings(run: &mut Run<'_>) -> Result<Vec<Value>, String> {
    let ours = format!("^({})\\.", OWN.join("|"));
    let args = ["config", "--null", "--get-regexp", &ours];
    let (_, all) = yes_no(run, &args)?;
    let value = |set: &str| {
        let (key, value) = set.split_once('\n').unwrap_or((set, ""));
        Value {
            key: key.into(),
            value: value.into(),
        }
    };
    Ok(all.split_terminator('\0').map(value).collect())
}

/// Whether git ignores `path`, tracked or not.
pub fn ignores(run: &mut Run<'_>, path: &str) -> Result<bool, String> {
    yes_no(run, &["check-ignore", "--quiet", "--no-index", "--", path]).map(|(yes, _)| yes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::Git;

    type Question = fn(&mut Run<'_>) -> Result<String, String>;

    const ID: &str = "0123456789abcdef0123456789abcdef01234567";

    /// (name, question with its answer as text, that text for exit 0 and a printed [`ID`], that text for exit 1).
    const QUESTIONS: &[(&str, Question, &str, &str)] = &[
        ("yes_no", |r| yes_no(r, &["any"]).map(|(yes, _)| said(yes)), "yes", "no"),
        ("id", |r| id(r, "a").map(none), ID, "none"),
        ("commit", |r| commit(r, "a").map(none), ID, "none"),
        ("known_commit", |r| known_commit(r, "a"), ID, "error"),
        ("ancestry", |r| ancestry(r, "a", "b").map(told), "yes", "no"),
        ("merge_base", |r| merge_base(r, "a", "b").map(none), ID, "none"),
        ("branch", |r| branch(r).map(none), ID, "none"),
        ("setting", |r| setting(r, &["--local"], "a.b").map(none), ID, "none"),
        ("settings", |r| settings(r, &[], "a.b").map(|v| v.trim().into()), ID, ID),
        ("settings_like", |r| settings_like(r, &[], "^a").map(|v| v.trim().into()), ID, ID),
        ("independent", |r| independent(r, &["a", "b"]).map(|v| v.join(" ")), ID, "error"),
        ("ignores", |r| ignores(r, "a").map(said), "yes", "no"),
    ];

    fn said(yes: bool) -> String {
        if yes { "yes" } else { "no" }.into()
    }

    /// Git's exit 0 with `word`.
    fn shallow(word: &str) -> Said {
        Said {
            code: Some(0),
            out: format!("{word}\n"),
            err: String::new(),
        }
    }

    fn none(found: Option<String>) -> String {
        found.unwrap_or_else(|| "none".into())
    }

    fn told(a: Ancestry) -> String {
        match a {
            Ancestry::Yes => said(true),
            Ancestry::No => said(false),
            Ancestry::Missing(name) => format!("missing {name}"),
        }
    }

    /// Only git's own no is a no: any other end is an error that holds git's words, for every question.
    #[test]
    fn every_question_reads_each_end_of_git_the_same_way() {
        for (name, ask, for_0, for_1) in QUESTIONS {
            for (code, want) in [
                (Some(0), *for_0),
                (Some(1), *for_1),
                (Some(2), "error"),
                (Some(128), "error"),
                (None, "error"),
            ] {
                let got = ask(&mut |args: &[&str]| {
                    if args.contains(&"--is-shallow-repository") {
                        return Ok(shallow("false"));
                    }
                    Ok(Said {
                        code,
                        out: format!("{ID}\n"),
                        err: if code == Some(1) { "" } else { "fatal: bad object" }.into(),
                    })
                });
                if want != "error" {
                    assert_eq!(got.as_deref(), Ok(want), "{name} at {code:?}");
                    continue;
                }
                let why = got.unwrap_err();
                let words = if code == Some(1) {
                    ["has no commit a", "named none"]
                } else {
                    ["fatal: bad object"; 2]
                };
                assert!(words.iter().any(|w| why.contains(w)), "{name} at {code:?}: {why}");
            }
            let not_started = ask(&mut |_: &[&str]| Err("cannot be run".into()));
            assert_eq!(not_started, Err("cannot be run".into()), "{name}");
        }
        let mut silent = |_: &[&str]| {
            Ok(Said {
                code: Some(0),
                ..Said::default()
            })
        };
        assert!(id(&mut silent, "a").unwrap_err().contains("printed nothing"));
        let mut warned = |_: &[&str]| {
            Ok(Said {
                code: Some(1),
                err: "warning: ignoring broken ref".into(),
                ..Said::default()
            })
        };
        assert!(id(&mut warned, "a").unwrap_err().contains("broken ref"));
        for refused in [
            id(&mut silent, "--all").map(none),
            ancestry(&mut silent, "a", "--all").map(told),
            merge_base(&mut silent, "--all", "a").map(none),
            setting(&mut silent, &[], "--unset").map(none),
        ] {
            assert!(refused.unwrap_err().contains("no name"));
        }
        assert!(
            id(&mut |_: &[&str]| Ok(shallow("warning: something")), "a")
                .unwrap_err()
                .contains("no id")
        );
    }

    /// The real git: what is there, what is not, what is damaged, and a folder that is no repository.
    #[test]
    fn the_real_git_tells_not_there_from_not_readable() {
        let d = tempfile::tempdir().unwrap();
        let repo = d.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let git = Git::new(&repo);
        let run = |args: &[&str]| git.text(args).unwrap().trim().to_string();
        run(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join(".gitignore"), "out/\n").unwrap();
        let blob = run(&["hash-object", "-w", ".gitignore"]);
        run(&["update-index", "--add", "--cacheinfo", &format!("100644,{blob},f")]);
        let tree = run(&["write-tree"]);
        let who = ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit-tree"];
        let old = run(&[&who[..], &[&tree, "-m", "old"]].concat());
        let new = run(&[&who[..], &[&tree, "-m", "new", "-p", &old]].concat());
        run(&["update-ref", "refs/heads/main", &new]);
        let absent = "a".repeat(40);

        assert_eq!(git.is_ancestor(&old, "main"), Ok(Ancestry::Yes));
        assert_eq!(git.is_ancestor("main", &old), Ok(Ancestry::No));
        assert_eq!(git.is_ancestor(&absent, "main"), Ok(Ancestry::Missing(absent.clone())));
        assert_eq!(git.is_ancestor("main", "gone"), Ok(Ancestry::Missing("gone".into())));
        assert_eq!(git.commit_id("main"), Ok(Some(new.clone())));
        assert_eq!(git.commit_id(&absent), Ok(None));
        assert_eq!(git.object_id("main:f"), Ok(Some(blob)));
        assert_eq!(git.object_id("main:gone"), Ok(None));
        assert_eq!(git.object_id("refs/heads/main:gone"), Ok(None));
        assert_eq!(git.commit_id("refs/heads/main~7"), Ok(None));
        assert_eq!(git.merge_base(&old, "main"), Ok(Some(old.clone())));
        assert_eq!(git.independent(&[&old, &new]), Ok(vec![new.clone()]));
        assert_eq!(git.is_shallow(), Ok(false));
        assert_eq!(git.branch(), Ok(Some("main".into())));
        assert_eq!(git.setting(&["--local"], "no.such"), Ok(None));
        assert_eq!(git.setting(&["--local"], "core.bare"), Ok(Some("false".into())));
        assert_eq!((git.ignores("out/x"), git.ignores("f")), (Ok(true), Ok(false)));
        run(&["update-ref", "--no-deref", "HEAD", &new]);
        assert_eq!(git.branch(), Ok(None));

        // A ref whose file is damaged or can't be read is there, and so is one whose commit is gone.
        let stash = repo.join(".git/refs/stash");
        assert_eq!(git.object_id("refs/stash"), Ok(None));
        std::fs::write(&stash, "").unwrap();
        assert!(git.object_id("refs/stash").unwrap_err().contains("broken ref"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::write(&stash, &new).unwrap();
            std::fs::set_permissions(&stash, std::fs::Permissions::from_mode(0o000)).unwrap();
            match std::fs::read(&stash) {
                Ok(_) => paddock_testkit::not_measured!("this user may read a file without rights", "run it as another user"),
                Err(_) => assert!(git.object_id("refs/stash").unwrap_err().contains("broken ref")),
            }
        }
        std::fs::remove_file(&stash).unwrap();
        std::fs::write(repo.join(".git/refs/heads/hollow"), &absent).unwrap();
        assert!(git.commit_id("refs/heads/hollow").unwrap_err().contains("is there"));
        std::fs::remove_file(repo.join(".git/refs/heads/hollow")).unwrap();

        // Where the history is cut, "not seen" is no "no"; a yes stays one.
        std::fs::write(repo.join(".git/shallow"), format!("{new}\n")).unwrap();
        // A reader asks this once, so it takes a new one.
        let git = Git::new(&repo);
        for why in [
            git.is_ancestor(&old, &new).map(told).unwrap_err(),
            git.merge_base(&old, &new).map(none).unwrap_err(),
        ] {
            assert!(why.contains("history of this clone is cut"), "{why}");
        }
        assert_eq!(git.is_ancestor(&new, "main"), Ok(Ancestry::Yes));
        std::fs::remove_file(repo.join(".git/shallow")).unwrap();

        // An object that can't be read is there.
        let file = repo.join(".git/objects").join(&new[..2]).join(&new[2..]);
        std::fs::rename(&file, d.path().join("whole")).unwrap();
        std::fs::write(&file, "no object").unwrap();
        for why in [git.commit_id(&new).unwrap_err(), git.is_ancestor(&old, &new).unwrap_err()] {
            assert!(why.contains("exit code 128") && why.contains("header"), "{why}");
        }

        let git = Git::new(d.path());
        for why in [
            git.commit_id("main").unwrap_err(),
            git.is_ancestor("a", "b").unwrap_err(),
            git.branch().unwrap_err(),
        ] {
            assert!(why.contains("not a git repository"), "{why}");
        }
    }
}

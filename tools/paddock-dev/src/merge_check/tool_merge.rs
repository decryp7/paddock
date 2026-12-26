//! The one entry for every merge a tool makes (user decision 337): the trial's merge (`ci dispatch --trial`, which `merge sync-member`
//! and the active-apps switch-on reach through `--trial` and `--activate`), the train merge of `merge member` and the parked queue's
//! merge of a pull request. [`merge`] writes the message (the subject, the member's trailers, the `Reverted:` lines known before, other
//! trailers), makes the merge through a [`Maker`], reads the branch's own answers from the merge as made (the one generator,
//! [`super::answer_lines`]), rewrites the message when they add lines, and runs the caller's merge check on the result.
//!
//! Before this, each tool wrote its message its own way, and the queue's merge carried no answers at all, so a member whose own
//! commits delete lines passed its trial and stopped the queue (rule 114, decision 322). How a merge is made stays the maker's:
//! [`TreeMaker`] writes the commit from a merged tree with `commit-tree` (no checkout, no hooks: the trial's clone), [`MergeMaker`] runs
//! `git merge --no-ff` in a checkout (hooks on for `merge member`, the queue's clone has them off). The audit
//! `no_source_file_writes_a_merge_message_outside_the_entry` fails when a tool makes a merge or writes its message anywhere else.

use crate::trailers;
use std::path::{Path, PathBuf};

/// What reads a merge commit made in a repository (its root and the commit) and returns lines for its message: the `Reverted:` lines
/// [`super::answer_lines`] gives in production.
pub type Answers<'a> = dyn Fn(&Path, &str) -> Result<Vec<String>, String> + 'a;

/// What the merge is and what its message says before the merge is read.
pub struct Spec<'a> {
    /// What makes the merge, for the error text (`trial`, `queue`, `merge member`).
    pub what: &'a str,
    /// The subject line.
    pub subject: String,
    /// The member as given: a branch or a `sync/<member>/<sha>` ref ([`trailers::named`]).
    pub member: &'a str,
    /// The member's commit (the merge's second parent).
    pub member_sha: &'a str,
    /// The full shas of the reverts the member re-lands (`Paddock-Reland`).
    pub relands: &'a [String],
    /// The `Reverted:` lines known before the merge is made (a re-landed revert's files, a preview's answers), in order.
    pub known: Vec<String>,
    /// Further trailers after the known lines (`Paddock-Trial-Activate`).
    pub extra: Vec<String>,
}

impl Spec<'_> {
    /// The trailer lines before the merge is read: the member's ([`trailers::member_lines`]), the known answers, the extra trailers.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = trailers::member_lines(&trailers::named(self.member), self.member_sha, self.relands);
        lines.extend(self.known.iter().cloned());
        lines.extend(self.extra.iter().cloned());
        lines
    }

    /// The message with `lines` as its trailer block.
    pub fn message(&self, lines: &[String]) -> String {
        trailers::with_block(&self.subject, lines)
    }
}

/// What a maker's attempt gave.
#[derive(Debug, PartialEq, Eq)]
pub enum Made {
    /// The merge commit.
    Commit(String),
    /// The merge was not made (a conflict, a refusing hook); git's output, stdout then stderr. What is left behind is the maker's.
    Refused(Ran),
    /// The member is already contained: git made no commit, HEAD is still this.
    Unchanged(String),
}

/// One git child's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ran {
    /// It exited 0.
    pub ok: bool,
    /// Its standard output (a runner that joins the two streams puts both here). After a good end it is all of it, or why it is not;
    /// after a bad one it is what there is, to show.
    pub out: Result<String, String>,
    /// Its standard error.
    pub err: String,
}

impl Ran {
    /// How git ended and what it said.
    pub fn of(out: &paddock_proc::Output) -> Ran {
        Ran {
            ok: out.success(),
            out: out.printed().map_err(|cut| cut.to_string()),
            err: out.stderr().shown(),
        }
    }

    /// Its standard output, to show.
    pub fn shown(&self) -> &str {
        self.out.as_ref().unwrap_or_else(|cut| cut)
    }
}

/// Makes the merge commit and rewrites its message. The merge's parents and tree are the maker's; the message is the entry's.
pub trait Maker {
    /// Makes the merge with `message`.
    fn make(&mut self, message: &str) -> Result<Made, String>;
    /// The merge `made` again with `message` (same parents and tree); returns the new commit.
    fn reword(&mut self, made: &str, message: &str) -> Result<String, String>;
}

/// What the entry gave.
#[derive(Debug)]
pub enum Merged<C> {
    /// The maker did not make the merge: its answer.
    Refused(Ran),
    /// The member was already contained; nothing was merged or checked.
    Unchanged(String),
    /// The merge, its message, and what the check said of it.
    Made {
        /// The merge commit (after a rewrite, the rewritten one).
        head: String,
        /// Its whole message.
        message: String,
        /// The `Reverted:` lines the merge's own reading added to the known ones.
        answered: Vec<String>,
        /// The check's answer.
        checked: C,
    },
}

/// Makes the merge `spec` describes through `maker`, adds the answers `answers` reads from it (`root` is the repository the commit is
/// in) and runs `check` on the result. A merge whose answers cannot be read is an error: it is not checked or used.
pub fn merge<C>(
    maker: &mut dyn Maker,
    root: &Path,
    spec: &Spec,
    answers: &Answers,
    check: &mut dyn FnMut(&Path, &str) -> C,
) -> Result<Merged<C>, String> {
    let mut lines = spec.lines();
    let mut head = match maker.make(&spec.message(&lines))? {
        Made::Commit(head) => head,
        Made::Refused(ran) => return Ok(Merged::Refused(ran)),
        Made::Unchanged(head) => return Ok(Merged::Unchanged(head)),
    };
    // What the member's own commits explain (a file it deletes lines from on purpose) is read from the merge as made, then written
    // into the message of the merge that is checked: the same lines a train merge of the member carries.
    let mut own = answers(root, &head).map_err(|e| format!("the {}'s merge could not be read for answers: {e}", spec.what))?;
    own.retain(|l| !lines.contains(l));
    if !own.is_empty() {
        lines.extend(own.iter().cloned());
        head = maker.reword(&head, &spec.message(&lines))?;
    }
    let checked = check(root, &head);
    Ok(Merged::Made {
        head,
        message: spec.message(&lines),
        answered: own,
        checked,
    })
}

/// The merge written from a merged tree with `git commit-tree` (no checkout and no hooks: the trial's clone, and the queue's reading
/// of a train it did not build). Nothing moves a ref.
pub struct TreeMaker<F> {
    /// git in the repository: the arguments after `git`, its answer; an error is a git that could not run.
    pub git: F,
    /// The merged tree.
    pub tree: String,
    /// The first parent (the target).
    pub first: String,
    /// The second parent (the member).
    pub second: String,
}

impl<F: FnMut(&[&str]) -> Result<Ran, String>> TreeMaker<F> {
    fn commit(&mut self, message: &str) -> Result<String, String> {
        let ran = (self.git)(&["commit-tree", &self.tree, "-p", &self.first, "-p", &self.second, "-m", message])?;
        if !ran.ok {
            return Err(format!("git commit-tree failed: {}", format!("{}{}", ran.shown(), ran.err).trim()));
        }
        Ok(ran.out?.trim().to_string())
    }
}

impl<F: FnMut(&[&str]) -> Result<Ran, String>> Maker for TreeMaker<F> {
    fn make(&mut self, message: &str) -> Result<Made, String> {
        self.commit(message).map(Made::Commit)
    }

    fn reword(&mut self, _made: &str, message: &str) -> Result<String, String> {
        self.commit(message)
    }
}

/// How [`MergeMaker`] hands git the message.
pub enum MessageArg {
    /// `-m <message>`.
    Inline,
    /// `-F <file>`: written before the call, removed after it (`merge member`: under the checkout's own git folder).
    File(PathBuf),
}

/// The merge made by `git merge --no-ff <member>` in a checkout, HEAD on the target; a rewrite is `git commit --amend`.
pub struct MergeMaker<F> {
    /// git in the checkout: the arguments after `git`, its answer; an error is a git that could not run.
    pub git: F,
    /// The member's commit.
    pub member_sha: String,
    /// How the message reaches git.
    pub how: MessageArg,
    /// Pass `--quiet`.
    pub quiet: bool,
    /// The `-c` pairs of the merge drivers, put before `merge` ([`crate::merge_drivers::merge_prefix`]: checked, never the clone's own
    /// configuration).
    pub drivers: Vec<String>,
}

impl<F: FnMut(&[&str]) -> Result<Ran, String>> MergeMaker<F> {
    fn head(&mut self) -> Result<String, String> {
        let ran = (self.git)(&["rev-parse", "HEAD"])?;
        if !ran.ok {
            return Err(format!(
                "git rev-parse HEAD failed: {}",
                format!("{}{}", ran.shown(), ran.err).trim()
            ));
        }
        Ok(ran.out?.trim().to_string())
    }

    /// Runs `lead` with the message and `tail` after it, the way [`MessageArg`] says.
    fn with_message(&mut self, lead: &[&str], message: &str, tail: &[&str]) -> Result<Ran, String> {
        let quiet: &[&str] = if self.quiet { &["--quiet"] } else { &[] };
        match &self.how {
            MessageArg::Inline => {
                let args: Vec<&str> = lead
                    .iter()
                    .chain(quiet)
                    .copied()
                    .chain(["-m", message])
                    .chain(tail.iter().copied())
                    .collect();
                (self.git)(&args)
            }
            MessageArg::File(file) => {
                let file = file.clone();
                std::fs::write(&file, message).map_err(|e| format!("cannot write {}: {e}", file.display()))?;
                let name = file.to_string_lossy().into_owned();
                let args: Vec<&str> = lead
                    .iter()
                    .chain(quiet)
                    .copied()
                    .chain(["-F", &name])
                    .chain(tail.iter().copied())
                    .collect();
                let ran = (self.git)(&args);
                let _ = std::fs::remove_file(&file);
                ran
            }
        }
    }
}

impl<F: FnMut(&[&str]) -> Result<Ran, String>> Maker for MergeMaker<F> {
    fn make(&mut self, message: &str) -> Result<Made, String> {
        let before = self.head()?;
        let sha = self.member_sha.clone();
        let drivers = self.drivers.clone();
        let mut lead: Vec<&str> = drivers.iter().map(String::as_str).collect();
        lead.extend(["merge", "--no-ff"]);
        let ran = self.with_message(&lead, message, &[&sha])?;
        if !ran.ok {
            return Ok(Made::Refused(ran));
        }
        let after = self.head()?;
        Ok(if after == before {
            Made::Unchanged(after)
        } else {
            Made::Commit(after)
        })
    }

    fn reword(&mut self, _made: &str, message: &str) -> Result<String, String> {
        let ran = self.with_message(&["commit", "--amend"], message, &[])?;
        if !ran.ok {
            return Err(format!(
                "git commit --amend (adding the merge's answers) failed: {}",
                format!("{}{}", ran.shown(), ran.err).trim()
            ));
        }
        self.head()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A merge that was made stays made when its long list of files was cut; only who reads that list is refused.
    #[test]
    fn a_good_end_stays_one_when_its_text_was_cut() {
        use paddock_proc::{Outcome, Output};
        let ran = Ran::of(&Output::fake(Outcome::fake_exit(0), "a\n", "").cut_stdout());
        assert!(ran.ok && ran.out.is_err() && ran.shown().contains("more than"), "{ran:?}");
        let ran = Ran::of(&Output::fake(Outcome::fake_exit(1), "CONFLICT\n", "").cut_stdout());
        assert!(!ran.ok && ran.shown().starts_with("CONFLICT"), "{ran:?}");
    }

    /// A maker that records what it was asked and makes commits named `c1`, `c2`, ...
    struct Fake {
        calls: RefCell<Vec<String>>,
        refuse: bool,
    }

    impl Maker for Fake {
        fn make(&mut self, message: &str) -> Result<Made, String> {
            self.calls.borrow_mut().push(format!("make {message}"));
            if self.refuse {
                return Ok(Made::Refused(Ran {
                    ok: false,
                    out: Ok("CONFLICT".into()),
                    err: String::new(),
                }));
            }
            Ok(Made::Commit("c1".into()))
        }
        fn reword(&mut self, made: &str, message: &str) -> Result<String, String> {
            self.calls.borrow_mut().push(format!("reword {made} {message}"));
            Ok("c2".into())
        }
    }

    fn spec(relands: &[String]) -> Spec<'_> {
        Spec {
            what: "trial",
            subject: "Merge feat/a into train/t".into(),
            member: "feat/a",
            member_sha: "abc1234567890",
            relands,
            known: vec!["Reverted: a.txt: known".into()],
            extra: vec!["Paddock-Trial-Activate: dyno".into()],
        }
    }

    #[test]
    fn the_message_is_the_members_trailers_then_the_known_lines_then_the_extra_ones() {
        let relands = vec!["r1".to_string()];
        let s = spec(&relands);
        assert_eq!(
            s.message(&s.lines()),
            "Merge feat/a into train/t\n\nPaddock-Member: feat/a\nPaddock-Sync-Sha: abc1234567890\nPaddock-Reland: r1\n\
Reverted: a.txt: known\nPaddock-Trial-Activate: dyno\n"
        );
    }

    #[test]
    fn answers_the_merge_adds_are_written_into_a_rewritten_merge_that_is_the_one_checked() {
        let mut m = Fake {
            calls: RefCell::default(),
            refuse: false,
        };
        let answers = |_: &Path, c: &str| -> Result<Vec<String>, String> {
            assert_eq!(c, "c1", "the answers are read from the merge as made");
            Ok(vec!["Reverted: a.txt: known".into(), "Reverted: b.txt: own".into()])
        };
        let mut seen = Vec::new();
        let out = merge(&mut m, Path::new("repo"), &spec(&[]), &answers, &mut |_, c| {
            seen.push(c.to_string())
        })
        .unwrap();
        let Merged::Made {
            head, message, answered, ..
        } = out
        else {
            panic!("made")
        };
        assert_eq!(head, "c2");
        assert_eq!(seen, ["c2"], "the check judges the merge that carries the answers");
        assert_eq!(answered, ["Reverted: b.txt: own"], "a known line is not written twice");
        assert!(
            message.ends_with("Paddock-Trial-Activate: dyno\nReverted: b.txt: own\n"),
            "{message}"
        );
        assert!(m.calls.borrow()[1].starts_with("reword c1 "), "{:?}", m.calls.borrow());
    }

    #[test]
    fn a_merge_with_nothing_to_add_is_checked_as_made_and_never_rewritten() {
        let mut m = Fake {
            calls: RefCell::default(),
            refuse: false,
        };
        let mut seen = Vec::new();
        let out = merge(&mut m, Path::new("repo"), &spec(&[]), &|_, _| Ok(Vec::new()), &mut |_, c| {
            seen.push(c.to_string())
        })
        .unwrap();
        assert!(matches!(out, Merged::Made { ref head, .. } if head == "c1"));
        assert_eq!(seen, ["c1"]);
        assert_eq!(m.calls.borrow().len(), 1);
    }

    #[test]
    fn a_refused_merge_is_neither_read_nor_checked_and_an_unreadable_one_is_an_error() {
        let mut m = Fake {
            calls: RefCell::default(),
            refuse: true,
        };
        let out = merge(&mut m, Path::new("repo"), &spec(&[]), &|_, _| panic!("not read"), &mut |_, _| {
            panic!("not checked")
        })
        .unwrap();
        assert!(matches!(out, Merged::Refused(ref r) if r.shown() == "CONFLICT"));
        let mut m = Fake {
            calls: RefCell::default(),
            refuse: false,
        };
        let e = merge(&mut m, Path::new("repo"), &spec(&[]), &|_, _| Err("no".into()), &mut |_, _| {
            panic!("not checked")
        })
        .unwrap_err();
        assert_eq!(e, "the trial's merge could not be read for answers: no");
    }

    /// The lines (1-based) of the Rust source `text` that make a merge or write a merge message anywhere but the entry: a committing
    /// `git merge --no-ff` (`--no-commit` writes no message), a `commit-tree`, or a message built with `trailers::with_block` or
    /// `trailers::member_lines`. Test items and comment lines are not read; `// tool-merge: <why>` on the line or the line above
    /// declares one that is not a merge (a one-parent commit).
    fn merge_writer_lines(text: &str) -> Vec<usize> {
        let production = crate::check::lex::rust::production_lines(text);
        let declared = |i: usize| {
            [Some(i), i.checked_sub(1)]
                .into_iter()
                .flatten()
                .filter_map(|j| production.get(j))
                .any(|l| l.split_once("// tool-merge:").is_some_and(|(_, why)| why.trim().len() > 3))
        };
        production
            .iter()
            .enumerate()
            .filter(|(_, l)| !l.trim_start().starts_with("//"))
            .filter(|(_, l)| {
                l.contains("with_block(")
                    || l.contains("member_lines(")
                    || l.contains("\"commit-tree\"")
                    || (l.contains("\"--no-ff\"") && !l.contains("\"--no-commit\""))
            })
            .filter(|(i, _)| !declared(*i))
            .map(|(i, _)| i + 1)
            .collect()
    }

    /// Positive control: the scan sees each way of writing a merge in a sample, and nothing in a comment, a test item, a `--no-commit`
    /// merge or a declared one-parent commit.
    #[test]
    fn the_scan_finds_every_way_of_writing_a_merge_and_nothing_else() {
        let sample = r#"fn a(g: &G) {
    g.git(&["merge", "--no-ff", "-m", &msg, sha]);
    let m = trailers::with_block("s", &lines);
    let l = trailers::member_lines(&who, sha, &[]);
    g.git(&["commit-tree", tree, "-p", a, "-p", b, "-m", m]);
    // g.git(&["merge", "--no-ff", "-m", m, sha]);
    g.git(&["merge", "--no-commit", "--no-ff", sha]);
    // tool-merge: one parent, not a merge (the throwaway)
    g.git(&["commit-tree", tree, "-p", tip, "-m", m]);
}
#[cfg(test)]
mod tests {
    fn t() { git(&["merge", "--no-ff", "-m", "x", "y"]); }
}
"#;
        assert_eq!(merge_writer_lines(sample), [2, 3, 4, 5]);
    }

    fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if paddock_testkit::path::is_dir(&p) {
                rust_files(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }

    /// Every tool-made merge goes through [`merge`] (user decision 337): no source file of this tool makes a merge or writes a merge
    /// message another way. The entry and the trailer writers it calls are the two files that may.
    #[test]
    fn no_source_file_writes_a_merge_message_outside_the_entry() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        assert!(files.len() > 50, "the scan read {} files: wrong folder?", files.len());
        let own = [Path::new("merge_check/tool_merge.rs"), Path::new("trailers.rs")];
        let mut bad = Vec::new();
        for f in &files {
            let rel = f.strip_prefix(&src).unwrap();
            // A test file (`tests.rs`, `*_tests.rs`, `tests_*.rs`, a `tests/` folder) is a `#[cfg(test)] mod` of its parent: its merges are
            // fixtures.
            let name = rel.file_stem().and_then(|n| n.to_str()).unwrap_or("");
            let test_file = name == "tests"
                || name.ends_with("_tests")
                || name.starts_with("tests_")
                || rel.components().any(|c| c.as_os_str() == "tests");
            if own.contains(&rel) || test_file {
                continue;
            }
            for n in merge_writer_lines(&std::fs::read_to_string(f).unwrap()) {
                bad.push(format!("{}:{n}", rel.display()));
            }
        }
        assert!(
            bad.is_empty(),
            "make a tool's merge and its message through merge_check::tool_merge::merge (a Maker for how it is made), not by hand: {bad:?}"
        );
    }
}

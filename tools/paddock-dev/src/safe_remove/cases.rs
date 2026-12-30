//! What a person can do to a checkout, and whether it may be removed then. It only asks: nothing is removed.
//!
//! The rule under test: what a question before a delete leaves out is proven harmless, and every other answer keeps the folder. A reviewer
//! made the first 42 cases on 29 December 2026, after three filters in a row had turned "there is something" into "nothing".
use super::{RepoDir, RepoKind, hidden_work, repo_proof};
use crate::worktree::git::git_at;
use std::path::Path;

const GOES: bool = true;
const STAYS: bool = false;

fn sh(dir: &Path, script: &str) -> String {
    let mut c = paddock_testkit::TestCommand::new("sh");
    c.current_dir(dir).args([
        "-c",
        &format!(
            "g() {{ git -c user.name=t -c user.email=t@example.invalid -c commit.gpgsign=false -c protocol.file.allow=always \"$@\"; }}\n{script}"
        ),
    ]);
    let o = c.output().unwrap();
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
        .trim()
        .replace('\n', " | ")
}

/// The two questions before git removes a worktree: the ordinary one and [`hidden_work`]. For a clone inside: its proof. None of them changes the index.
#[test]
fn a_checkout_goes_only_when_everything_in_it_is_proven_to_be_elsewhere() {
    let base = "g init -q -b main . && mkdir d && printf 'a\\nb\\n' > a && printf x > d/f && printf 's\\n' > r.sh && printf '/ign/\\n' > .gitignore && g add . && g commit -qm base && g update-ref refs/remotes/origin/main HEAD";
    let mark = "g update-index --assume-unchanged a d/f";
    #[rustfmt::skip]
    let cases: Vec<(bool, &str, String)> = vec![
        (GOES, "plain clean", String::new()),
        (STAYS, "marked file is a folder now", format!("{mark}; rm a; mkdir a; echo only > a/x")),
        (STAYS, "marked file's folder is a link now", format!("{mark}; rm -r d; ln -s /tmp d")),
        (STAYS, "marked, rights changed only", format!("{mark}; chmod +x a")),
        (GOES, "fileMode off, rights changed", "g config core.fileMode false; chmod +x a".into()),
        (STAYS, "marked file is a link now", format!("{mark}; rm a; ln -s b a")),
        (STAYS, "same size and time, new content", "cp -p a k; g update-index --refresh; printf 'A\\nB\\n' > a; touch -r k a; rm k; g config core.checkStat minimal; g config core.trustctime false".into()),
        (STAYS, "sparse, file made again, other content", "g sparse-checkout set --cone nowhere; mkdir -p d; echo new > d/f; g ls-files -v".into()),
        (GOES, "sparse, file made again, same content", "g sparse-checkout set --cone nowhere; mkdir -p d; printf x > d/f".into()),
        (STAYS, "sparse index, other content", "g sparse-checkout set --cone --sparse-index nowhere; mkdir -p d; echo new > d/f".into()),
        (STAYS, "split index, marked", format!("g config core.splitIndex true; {mark}; echo new > a")),
        (GOES, "split index, clean", "g config core.splitIndex true; g update-index --split-index".into()),
        (GOES, "untracked cache, clean", "g config core.untrackedCache true; g update-index --untracked-cache".into()),
        (STAYS, "fsmonitor hook that lies", "printf '#!/bin/sh\\nprintf \"t\\\\0\"\\n' > .git/lie; chmod +x .git/lie; g config core.fsmonitor \"$PWD/.git/lie\"; g status -s; echo new > a; echo by-git: $(g status --porcelain)".into()),
        (STAYS, "after git add, the kind of line ends: both \\r would be gone", "g config core.autocrlf input; printf 'a\\r\\nb\\r\\n' > a; g add a".into()),
        (GOES, "after git add, line ends that git writes again: nothing is lost", "g config core.autocrlf true; printf 'a\\r\\nb\\r\\n' > a; g add a".into()),
        (STAYS, "autocrlf, content changed, marked", format!("g config core.autocrlf true; {mark}; printf 'a\\r\\nc\\r\\n' > a")),
        (STAYS, "CRLF in a commit, text by attributes", "printf 'q\\r\\n' > r.sh; g add r.sh; g commit -qm crlf; g update-ref refs/remotes/origin/main HEAD; printf '*.sh text eol=lf\\n' > .gitattributes; g add .gitattributes; g commit -qm attr; g update-ref refs/remotes/origin/main HEAD; rm .git/index; g reset -q --hard; echo by-git: $(g status --porcelain)".into()),
        (STAYS, "the same after git restore", "printf 'q\\r\\n' > r.sh; g add r.sh; g commit -qm crlf; printf '*.sh text eol=lf\\n' > .gitattributes; g add .gitattributes; g commit -qm attr; g update-ref refs/remotes/origin/main HEAD; rm r.sh; g restore r.sh; echo by-git: $(g status --porcelain)".into()),
        (STAYS, "clean filter drops the new line: \"secret\" would be gone", "echo 'a filter=f' > .git/info/attributes; g config filter.f.clean 'sed /secret/d'; echo secret >> a; echo by-git: $(g status --porcelain)".into()),
        (STAYS, "after git add, a clean filter: \"secret\" would be gone", "echo 'a filter=f' > .git/info/attributes; g config filter.f.clean 'sed /secret/d'; echo secret >> a; g add a; echo by-git: $(g status --porcelain)".into()),
        (STAYS, "after git add, a clean filter and a mark: \"secret\" would be gone", "echo 'a filter=f' > .git/info/attributes; g config filter.f.clean 'sed /secret/d'; echo secret >> a; g add a; g update-index --assume-unchanged a".into()),
        (STAYS, "after git add, a filter both ways: smudge is not started, so what it writes is not known", "echo 'a filter=f' > .git/info/attributes; g config filter.f.clean 'sed s/A/a/'; g config filter.f.smudge 'touch ../started; sed s/a/A/'; printf 'A\\nb\\n' > a; g add a".into()),
        (STAYS, "nested: worktree of another repo, after git add, a clean filter: \"secret\" would be gone", "g clone -q . \"$T/src\"; g clone -q \"$T/src\" \"$T/o\"; g -C \"$T/o\" worktree add -q --detach \"$PWD/ign/n\"; cd ign/n; echo 'a filter=f' > \"$T/o/.git/info/attributes\"; g config filter.f.clean 'sed /secret/d'; echo secret >> a; g add a; echo by-git: $(g status --porcelain)".into()),
        (GOES, "a link that git wrote as a plain file", "ln -s b l; g add l; g commit -qm l; g update-ref refs/remotes/origin/main HEAD; g config core.symlinks false; rm l; g checkout -q -- l".into()),
        (STAYS, "after git add, a link that is a plain file, a clean filter: \"secret\" would be gone", "ln -s b l; g add l; g commit -qm l; g update-ref refs/remotes/origin/main HEAD; g config core.symlinks false; rm l; g checkout -q -- l; echo 'l filter=f' > .git/info/attributes; g config filter.f.clean 'cat >/dev/null; printf b'; echo secret > l; g add l; echo by-git: $(g status --porcelain)".into()),
        (GOES, "way out: the file as it is stored", "echo 'a filter=f' > .git/info/attributes; g config filter.f.clean 'sed /secret/d'; echo secret >> a; g add a; g cat-file blob HEAD:a > a; g add a".into()),
        (STAYS, "after git add, a name with a quotation mark and a new line: its \\r would be gone", "n=$(printf 'q\"\\\\\\nm'); printf 'a\\n' > \"$n\"; g add .; g commit -qm q; g update-ref refs/remotes/origin/main HEAD; g config core.autocrlf input; printf 'a\\r\\n' > \"$n\"; g add .; g ls-files | head -5".into()),
        (GOES, "the same name, unchanged", "n=$(printf 'q\"\\\\\\nm'); printf 'a\\n' > \"$n\"; g add .; g commit -qm q; g update-ref refs/remotes/origin/main HEAD".into()),
        (STAYS, "clean filter that talks", "echo 'a filter=f' > .git/info/attributes; g config filter.f.clean 'echo hello >&2; cat'".into()),
        (STAYS, "clean filter that fails, not required", "echo 'a filter=f' > .git/info/attributes; g config filter.f.clean false".into()),
        (STAYS, "clean filter that fails, required, marked", format!("{mark}; echo 'a filter=f' > .git/info/attributes; g config filter.f.clean false; g config filter.f.required true; echo new > a")),
        (GOES, "filter missing, content smudged", "echo 'a filter=nobody-has-this' > .git/info/attributes".into()),
        (STAYS, "core.ignoreStat, touched", "g config core.ignoreStat true; g checkout -q HEAD -- a; echo new > a; echo by-git: $(g status --porcelain)".into()),
        (STAYS, "no commit yet", "rm -rf .git; g init -q; ".into()),
        (STAYS, "way out: add and commit with the mark on", format!("{mark}; echo new > a; g add a; g commit -m x; echo by-git: $(g status --porcelain)")),
        (GOES, "way out: the message's second advice", format!("{mark}; echo new > a; g update-index --no-assume-unchanged --no-skip-worktree a; g restore a")),
        (GOES, "way out: ignoreStat, second advice", "g config core.ignoreStat true; g checkout -q HEAD -- a; echo new > a; g update-index --no-assume-unchanged --no-skip-worktree a; g restore a".into()),
        (STAYS, "nested: plain, unpushed branch", "mkdir -p ign/n; cd ign/n; g init -q; g commit -q --allow-empty -m only".into()),
        (STAYS, "nested: bare, unpushed", "mkdir -p ign/n; cd ign/n; g init -q; g commit -q --allow-empty -m only; cd ..; g clone -q --bare n b.git; rm -rf n; ls".into()),
        (STAYS, "nested: clone, commit on a detached HEAD", "g clone -q . \"$T/src\"; g clone -q \"$T/src\" ign/n; cd ign/n; g checkout -q --detach; g commit -q --allow-empty -m only; g rev-list --count HEAD --not --remotes".into()),
        (STAYS, "nested: clone, commit only under a tag", "g clone -q . \"$T/src\"; g clone -q \"$T/src\" ign/n; cd ign/n; g checkout -q --detach; g commit -q --allow-empty -m only; g tag keep; g checkout -q main".into()),
        (GOES, "nested: pushed clone", "g clone -q . \"$T/src\"; g clone -q \"$T/src\" ign/n".into()),
        (STAYS, "nested: worktree of another repo, unpushed", "g clone -q . \"$T/src\"; g clone -q \"$T/src\" \"$T/o\"; g -C \"$T/o\" worktree add -q --detach \"$PWD/ign/n\"; cd ign/n; g commit -q --allow-empty -m only".into()),
        (GOES, "nested: worktree of another repo, pushed", "g clone -q . \"$T/src\"; g clone -q \"$T/src\" \"$T/o\"; g -C \"$T/o\" worktree add -q --detach \"$PWD/ign/n\"".into()),
        (STAYS, "nested: separate git dir", "mkdir ign; g init -q --separate-git-dir \"$T/sep\" ign/n".into()),
        (STAYS, "nested: .git file to nowhere", "mkdir -p ign/n; echo 'gitdir: /nowhere' > ign/n/.git".into()),
        (STAYS, "nested: .git is a link", "mkdir -p ign/n; g init -q \"$T/l\"; ln -s \"$T/l\"/.git ign/n/.git".into()),
        (GOES, "nested: a folder that links to a repository", "mkdir ign; g init -q \"$T/m\"; ln -s \"$T/m\" ign/n".into()),
        (GOES, "nested: an ignored change inside it", "g clone -q . \"$T/src\"; g clone -q \"$T/src\" ign/n; mkdir ign/n/ign; echo x > ign/n/ign/y".into()),
        (STAYS, "submodule, marked change in it", "g clone -q . \"$T/src\"; g submodule --quiet add \"$T/src\" sub; g commit -qm sub; g update-ref refs/remotes/origin/main HEAD; cd sub; g update-index --assume-unchanged a; echo new > a".into()),
        (GOES, "a broken name in the checkout's own repository", "echo junk > .git/refs/heads/broken".into()),
        (GOES, "way out: mark off, then commit", format!("{mark}; echo new > a; g update-index --no-assume-unchanged --no-skip-worktree a; g commit -qam x")),
        (STAYS, "marked file in a folder that is a file now", format!("{mark}; rm -r d; echo new > d")),
        (STAYS, "nested: clone, commit on another branch", "g clone -q . \"$T/src\"; g clone -q \"$T/src\" ign/n; cd ign/n; g checkout -q -b other; g commit -q --allow-empty -m only; g checkout -q main".into()),
        (STAYS, "nested: clone, commit that only a note names", "g clone -q . \"$T/src\"; g clone -q \"$T/src\" ign/n; cd ign/n; g notes add -m only".into()),
        (STAYS, "nested: clone, a tag that names a file's content", "g clone -q . \"$T/src\"; g clone -q \"$T/src\" ign/n; cd ign/n; g tag words $(echo only | g hash-object -w --stdin)".into()),
        (GOES, "nested: clone, a tag with words on a pushed commit", "g clone -q . \"$T/src\"; g clone -q \"$T/src\" ign/n; cd ign/n; g tag -a -m words v1".into()),
        (STAYS, "nested: clone, a stash", "g clone -q . \"$T/src\"; g clone -q \"$T/src\" ign/n; cd ign/n; echo only > a; g stash -q".into()),
        (STAYS, "nested: clone, a marked file is a folder now", "g clone -q . \"$T/src\"; g clone -q \"$T/src\" ign/n; cd ign/n; g update-index --assume-unchanged a; rm a; mkdir a; echo only > a/x".into()),
        (STAYS, "nested: clone, a broken name", "g clone -q . \"$T/src\"; g clone -q \"$T/src\" ign/n; cd ign/n; echo junk > .git/refs/heads/broken".into()),
        (STAYS, "nested: worktree of another repo, a commit that only refs/worktree names", "g clone -q . \"$T/src\"; g clone -q \"$T/src\" \"$T/o\"; g -C \"$T/o\" worktree add -q --detach \"$PWD/ign/n\"; cd ign/n; g update-ref refs/worktree/kept $(g commit-tree -m only HEAD^{tree})".into()),
        (STAYS, "a name with a new line", "printf only > \"$(printf 'n\\nm')\"".into()),
        (STAYS, "nested: worktree of another repo, a commit of its own bisect", "g clone -q . \"$T/src\"; g clone -q \"$T/src\" \"$T/o\"; g -C \"$T/o\" worktree add -q --detach \"$PWD/ign/n\"; cd ign/n; g update-ref refs/bisect/bad $(g commit-tree -m only HEAD^{tree})".into()),
        (STAYS, "nested: worktree of another repo, a rebase that stopped", "g clone -q . \"$T/src\"; g clone -q \"$T/src\" \"$T/o\"; g -C \"$T/o\" worktree add -q --detach \"$PWD/ign/n\"; cd ign/n; g commit -q --allow-empty -m only; g rebase -q --exec false HEAD~1; g checkout -q origin/main".into()),
        (STAYS, "a commit of its own bisect", "g update-ref refs/bisect/bad $(g commit-tree -m only HEAD^{tree})".into()),
        (STAYS, "a commit that only refs/worktree names", "g update-ref refs/worktree/kept $(g commit-tree -m only HEAD^{tree})".into()),
        (GOES, "a bisect among pushed commits", "g update-ref refs/bisect/bad HEAD".into()),
        (STAYS, "a rebase that stopped", "g checkout -q --detach; g commit -q --allow-empty -m only; g rebase -q --exec false HEAD~1".into()),
        (STAYS, "a tag that names a file's content, of this worktree", "g update-ref refs/worktree/words $(echo only | g hash-object -w --stdin)".into()),
    ];
    let mut wrong = Vec::new();
    for (goes, name, script) in &cases {
        let d = tempfile::tempdir().unwrap();
        let repo = d.path().join("r");
        std::fs::create_dir(&repo).unwrap();
        let made = sh(&repo, &format!("T=$(cd .. && pwd)\n{base}\n{script}"));
        let index = || std::fs::read(repo.join(".git/index")).ok();
        let before = index();
        let first = git_at(&repo).uncommitted(&[]).map_err(String::from);
        // A clone inside always keeps the worktree. Its own proof is what a folder that this tool made is asked before it goes.
        let nested = repo.join("ign/n");
        let is_clone =
            nested.symlink_metadata().is_ok_and(|m| m.is_dir()) && nested.join(".git").symlink_metadata().is_ok_and(|m| m.is_dir());
        let second = match hidden_work(&repo) {
            Ok(()) if is_clone => Err("a clone inside was let go".into()),
            Err(_) if is_clone => repo_proof(
                &RepoDir {
                    path: nested,
                    kind: RepoKind::Full,
                },
                &repo,
            ),
            other => other,
        };
        // The smudge filter is a program of somebody's, and the question must not start it.
        assert!(
            !d.path().join("started").try_exists().unwrap(),
            "{name}: the smudge filter was started"
        );
        let does = first.as_ref().is_ok_and(Vec::is_empty) && second.is_ok();
        if does != *goes || index() != before {
            wrong.push(format!(
                "{name}: goes={does}, wanted {goes}, index the same: {}\n  made: {made}\n  status: {first:?}\n  hidden: {second:?}",
                index() == before
            ));
        }
    }
    // Two versions of git can answer differently, so the message names the one that ran.
    assert!(
        wrong.is_empty(),
        "{} of {} cases, {:?} at {:?}:\n{}",
        wrong.len(),
        cases.len(),
        git_at(Path::new(".")).text(&["version"]),
        crate::git_env::git().get_program(),
        wrong.join("\n")
    );
}

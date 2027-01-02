//! The variables that point git at one repository, folder or index (`git -C <dir>` does not override them).
//!
//! Git runs a hook with `GIT_DIR` set (a linked worktree's own git folder, for `pre-push`). A program the hook starts that runs
//! `git -C <other worktree> ...` would then read the hook's repository, not `<other worktree>`: `./dev check --pre-push` plans the
//! pushed commit in a throw-away worktree, and its `git ls-files` listed the files of the pushing worktree's HEAD (Paddock train 14,
//! 2026-11-17: "ui/projects/paddock-ui/scroll/ng-package.json could not be read"). A git call that names its folder removes these
//! first; so does the environment handed to the gates. They do not restrict the child (ER-47): they only point it somewhere.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use paddock_proc::{Limits, RunError};
use std::collections::HashMap;
use std::process::Command;

/// Names of the variables that select a repository, work tree, index or object store (one list, with the planner's reader).
pub use paddock_repo_graph::GIT_REPO_VARS as REPO_VARS;

/// Variables that change what git answers and that no setting on the command line can take back: another program that prints the difference
/// (difftastic is set up this way), its options, another reading of the paths we name, another commit's file attributes, and git's reports about
/// itself, which stand where it also says what an answer lacks ([`crate::git::left_out`]).
pub const ANSWER_VARS: [&str; 20] = [
    "GIT_EXTERNAL_DIFF",
    "GIT_DIFF_OPTS",
    "GIT_LITERAL_PATHSPECS",
    "GIT_GLOB_PATHSPECS",
    "GIT_NOGLOB_PATHSPECS",
    "GIT_ICASE_PATHSPECS",
    "GIT_ATTR_SOURCE",
    "GIT_TRACE",
    "GIT_TRACE_CURL",
    "GIT_TRACE_FSMONITOR",
    "GIT_TRACE_PACKET",
    "GIT_TRACE_PACK_ACCESS",
    "GIT_TRACE_PERFORMANCE",
    "GIT_TRACE_REFS",
    "GIT_TRACE_SETUP",
    "GIT_TRACE_SHALLOW",
    "GIT_TRACE2",
    "GIT_TRACE2_EVENT",
    "GIT_TRACE2_PERF",
    "GIT_CURL_VERBOSE",
];

/// What no git of ours is given: [`REPO_VARS`] and [`ANSWER_VARS`].
pub fn never_given() -> impl Iterator<Item = &'static str> {
    REPO_VARS.into_iter().chain(ANSWER_VARS)
}

/// A `git` child with no repository-selecting variable of ours: the one way paddock-dev starts git itself (a bare `command("git")` is
/// refused by the source check below, ER-21: the class "a hook's `GIT_DIR` reaches a `git -C <other folder>`" had four instances).
///
/// Two others start git and are told none of this: the planner's reader (`paddock_repo_graph::GitHistory`), which asks for names only and
/// without renames, and `run` (`crates/paddock-run`: `program.rs`, `rules/copy.rs`, `rules/status.rs`).
#[cfg_attr(test, track_caller)]
pub fn git() -> Command {
    #[cfg(test)]
    crate::git_played::refuse_a_way_past();
    let mut cmd = paddock_proc::command("git");
    remove_from(&mut cmd);
    cmd.envs(NEVER_WAITS).args(plain_args());
    cmd
}

/// Runs the git that `make` builds, with `input` as its standard input, and tells `on_start` who it is ([`paddock_proc::run_bounded_noting`]).
///
/// It is the one place where a test can play git (`git_played`): what goes to git is read from the finished command, so nobody can tell
/// it something else. Git is built inside `make`, because [`git`] refuses outside of it while a test plays one.
///
/// # Errors
/// Git could not be started or waited for.
pub fn run(
    make: impl FnOnce() -> Command,
    input: Option<Vec<u8>>,
    limits: Limits,
    on_start: &dyn Fn(Option<paddock_proc::ProcessId>),
) -> Result<paddock_proc::Output, RunError> {
    let real = |cmd: Command| match input.clone() {
        Some(input) => paddock_proc::run_bounded_with_input_noting(cmd, input, limits, on_start),
        None => paddock_proc::run_bounded_noting(cmd, limits, on_start),
    };
    #[cfg(test)]
    return crate::git_played::run(make, input.as_deref(), real);
    #[cfg(not(test))]
    real(make())
}

/// `program` as a child: [`git`] for git, any other as it is. For the places that start whatever program they are given.
#[cfg_attr(test, track_caller)]
pub fn program(program: &str) -> Command {
    if program == "git" { git() } else { paddock_proc::command(program) }
}

/// What a person or a repository can set in git that changes an answer this tool reads, each at the value git has without it. Every git
/// that paddock-dev starts itself is told these first ([`git`], [`crate::ci_tool::ToolCall`]); what a caller asks for behind them wins.
///
/// Example: with `color.ui = always` the names that `git grep -l` prints carry colours, no file has such a name, and the planner's graph had
/// no reader at all. Measured with git 2.98 over the forms in the test below; each of these changed at least one of them.
///
/// `diff.external` has no neutral value, so a `git diff` whose lines are read says `--no-ext-diff --no-textconv` ([`crate::git_diff::DIFF_FLAGS`]).
pub const PLAIN: [&str; 27] = [
    // `grep -l`, `diff`, `branch`, `status --short` with `always`: escape codes in the names and lines. No file has such a name, so the
    // planner found no reader of anything. `color.ui` alone is not enough, because the narrower key wins.
    "color.ui=false",
    "color.grep=false",
    "color.diff=false",
    "color.branch=false",
    "color.status=false",
    // `grep -n` with `true`: one more number in the line, and the roadmap's search dropped every line.
    "grep.column=false",
    // `grep` with `true`: a number in front of the text.
    "grep.lineNumber=false",
    // `grep` with `fixed`: the pattern is taken for the text itself, and nothing is found. `basic` is git's own, and with it
    // `grep.extendedRegexp` counts for nothing.
    "grep.patternType=basic",
    // `status`, `diff` with a file monitor that says "nothing changed": a changed file and a new one are left out. Git looks by itself.
    "core.fsmonitor=false",
    // The next five, with the one above, let `status` believe its index instead of the files. They are what was found on 2026-12-29 in
    // git-config(1) of 2.98, each tried; a newer git can have more (`feature.manyFiles` switches the first of them on, a split index hides
    // nothing). All that git remembers stands in the index, so a look with a new one ([`crate::git::Git::told_not_to_look`]) needs none of
    // them, and that look is what a delete goes by.
    // `status` with a list of new files from an earlier look: git believes it while the folder's time and size are the same, in whole seconds
    // unless `core.useNanosec` is set. So a file that came in the same second is left out. Git drops the list from the index then.
    "core.untrackedCache=false",
    // `status` with `minimal`: another file of the same size and time in a file's place.
    "core.checkStat=default",
    // `status` with `false`: a file with other content, whose size is the same and whose time was put back.
    "core.trustctime=true",
    // `checkout` and `worktree add` with `true` mark what they write, and no later `status` looks at a marked file.
    "core.ignoreStat=false",
    // `status` in a sparse checkout with `true`: git doesn't look whether a file that is left out lies there after all.
    "sparse.expectFilesOutsideOfPatterns=false",
    // `branch`, `tag` with `always`: many names in one line. It wins over `column.branch` and `column.tag`.
    "column.ui=never",
    // `log --format=...` with `true`: "Good signature" and the key stand before each answer.
    "log.showSignature=false",
    // `log --name-only` with `false`: the first commit names no files, so nobody sees what it added.
    "log.showRoot=true",
    // `log --format=%s` with another one: bytes that are no UTF-8.
    "i18n.logOutputEncoding=UTF-8",
    // `diff --name-status` and `log --name-only` with `false` or `copies`: a moved file is a deleted and a new one, or a copy.
    "diff.renames=true",
    // `diff -M` with a number, or git's own 1000, over more moved and changed files than that: git looks only for the files that were moved
    // whole, warns, and calls the others deleted and new. 0 is no limit.
    "diff.renameLimit=0",
    // `merge-tree` and `merge` with a number: the same for a file that one side moved and the other one changed. 0 is git's own, 7000.
    "merge.renameLimit=0",
    // `diff --name-status` in a subfolder with `true`: only that folder, and names without it.
    "diff.relative=false",
    // `diff` and `log -p`: the names in the patch without `a/` and `b/`, or with other letters.
    "diff.noprefix=false",
    "diff.srcPrefix=a/",
    "diff.dstPrefix=b/",
    // `status --porcelain` with `false`: as `diff.renames`.
    "status.renames=true",
    // `status --porcelain` with `no`: a folder with a new file in it is clean, and `git worktree remove` deletes it
    // (`a_setting_of_the_repository_takes_nothing_from_gits_own_refusal`).
    "status.showUntrackedFiles=normal",
];

/// [`PLAIN`] as the first arguments of a git.
pub fn plain_args() -> impl Iterator<Item = &'static str> {
    PLAIN.into_iter().flat_map(|setting| ["-c", setting])
}

/// What keeps every git of ours from waiting for somebody: no question for a name or a password (nobody would see it, and git says itself
/// what is missing), and the end of a silent server.
///
/// It makes git end a transfer in which not one byte came for five minutes (`paddock_proc::STALL`). A git that waits for a silent server uses no
/// processor time worth the name, so this is what tells it from one that works.
pub const NEVER_WAITS: [(&str, &str); 3] = [
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_HTTP_LOW_SPEED_LIMIT", "1"),
    ("GIT_HTTP_LOW_SPEED_TIME", "300"),
];

/// Settings for a git that another program starts, as `GIT_CONFIG_*` variables. `taken` settings stand in the environment already; these come
/// after them. They hold for this child and what it starts, but git doesn't pass them to the side that serves a local fetch or push.
pub fn config_env(taken: usize, settings: impl IntoIterator<Item = (String, String)>) -> Vec<(String, String)> {
    let mut env = Vec::new();
    let mut n = taken;
    for (key, value) in settings {
        env.push((format!("GIT_CONFIG_KEY_{n}"), key));
        env.push((format!("GIT_CONFIG_VALUE_{n}"), value));
        n += 1;
    }
    env.push(("GIT_CONFIG_COUNT".to_string(), n.to_string()));
    env
}

/// Removes them from one child's environment.
pub fn remove_from(cmd: &mut Command) {
    for v in never_given() {
        cmd.env_remove(v);
    }
}

/// An environment map without them.
pub fn without(env: &HashMap<String, String>) -> HashMap<String, String> {
    env.iter()
        .filter(|(k, _)| !REPO_VARS.contains(&k.to_ascii_uppercase().as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// The lines of `text` that start git directly (`command("git")`, `Command::new("git")`), with their 1-based numbers: what
/// [`git`] is for. `ToolCall::new("git")`, `Exec::run("git", ..)` and a test's `TestCommand::new("git")` are not named here: they strip the
/// variables themselves.
#[cfg(test)]
fn bare_git_lines(text: &str) -> Vec<usize> {
    text.lines()
        .enumerate()
        .filter(|(_, l)| {
            let l = l.trim_start().replace("TestCommand::new(", "");
            !l.starts_with("//") && (l.contains("command(\"git\")") || l.contains("Command::new(\"git\")"))
        })
        .map(|(i, _)| i + 1)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if paddock_testkit::path::is_dir(&p) {
                rust_files(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }

    /// Positive control: the scan sees a bare start in a sample, ignores a comment and the builder's own call.
    #[test]
    fn the_scan_finds_a_bare_git_start_and_nothing_else() {
        let sample = "let a = command(\"git\");\n// command(\"git\")\nlet b = std::process::Command::new(\"git\");\nlet c = git_env::git();\nlet d = TestCommand::new(\"git\");\n";
        assert_eq!(bare_git_lines(sample), [1, 3]);
    }

    /// Every source file of this tool starts git through [`git`] (the class: a hook's `GIT_DIR` reaching `git -C <folder>`).
    #[test]
    fn no_source_file_starts_git_without_the_builder() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        assert!(files.len() > 50, "the scan read {} files: wrong folder?", files.len());
        let mut bad = Vec::new();
        for f in files.iter().filter(|f| !f.ends_with("git_env.rs")) {
            for n in bare_git_lines(&std::fs::read_to_string(f).unwrap()) {
                bad.push(format!("{}:{n}", f.strip_prefix(&src).unwrap().display()));
            }
        }
        assert!(
            bad.is_empty(),
            "start git with `crate::git_env::git()`, not a bare command: {bad:?}"
        );
    }

    #[test]
    fn the_map_loses_exactly_the_repository_variables() {
        let env: HashMap<String, String> = [("GIT_DIR", "/x"), ("git_index_file", "i"), ("PATH", "/bin"), ("GIT_EDITOR", "true")]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let got = without(&env);
        let mut keys: Vec<_> = got.keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["GIT_EDITOR", "PATH"]);
    }

    /// Both ways to start git ask nobody for a password, and end at a silent server after as long as any program may stand still.
    #[test]
    fn every_git_asks_nobody_and_gives_up_a_silent_server() {
        assert_eq!(NEVER_WAITS[2].1, paddock_proc::STALL.as_secs().to_string());
        let none = HashMap::new();
        for cmd in [git(), crate::ci_tool::ToolCall::new("git").command(&none)] {
            for (name, value) in NEVER_WAITS {
                let set = cmd.get_envs().find(|(k, _)| *k == name).and_then(|(_, v)| v);
                assert_eq!(set, Some(std::ffi::OsStr::new(value)), "{name}");
            }
        }
        let other = crate::ci_tool::ToolCall::new("npm").command(&none);
        assert!(!other.get_envs().any(|(k, _)| k == NEVER_WAITS[0].0));
    }

    /// Every setting of [`PLAIN`], as a person could have it: a plain git answers differently then, and ours as if it were not there.
    #[test]
    fn a_persons_settings_change_no_answer_of_ours() {
        let d = tempfile::tempdir().unwrap();
        let repo = d.path().join("repo");
        std::fs::create_dir_all(repo.join("sub")).unwrap();
        // One home for each setting, and one without any.
        let plain = |home: &str, folder: &str, args: &[&str]| {
            let mut c = paddock_testkit::TestCommand::new_in("git", &d.path().join(home));
            let out = c.current_dir(repo.join(folder)).args(args).output().unwrap();
            assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
            out.stdout
        };
        let make = |args: &[&str]| drop(plain("no-setting", "", args));
        make(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("sub/a.txt"), "token \u{fc}\n".repeat(9)).unwrap();
        make(&["add", "."]);
        make(&["commit", "-q", "-m", "one \u{fc}"]);
        make(&["branch", "second"]);
        make(&["mv", "sub/a.txt", "b.txt"]);
        // Two files that are moved, renamed and also changed: over a limit of one. With their old names git would find them without a search.
        for name in ["c", "d"] {
            let text = name.repeat(20) + "\n";
            std::fs::write(repo.join(name), text.repeat(9)).unwrap();
        }
        make(&["add", "c", "d"]);
        make(&["commit", "-q", "-m", "two \u{fc}", "--", "c", "d"]);
        for name in ["c", "d"] {
            make(&["mv", name, &format!("sub/new-{name}")]);
            let text = name.repeat(20) + "\n";
            std::fs::write(repo.join(format!("sub/new-{name}")), text.repeat(8) + "new\n").unwrap();
        }
        std::fs::write(repo.join("untracked"), "").unwrap();
        let log = ["log", "-1", "--format=%s"];
        let changed = ["diff", "--name-status", "HEAD"];
        let status = ["status", "--porcelain"];
        let text = ["diff", "--no-color", "HEAD"];
        #[rustfmt::skip]
        let mut table: Vec<(&str, &str, &str, &[&str])> = vec![
            ("color.ui", "always", "", &["grep", "-l", "token"]),
            ("color.grep", "always", "", &["grep", "-l", "token"]),
            ("color.diff", "always", "", &["diff", "HEAD"]),
            ("color.branch", "always", "", &["branch"]),
            ("color.status", "always", "", &["status", "--short"]),
            ("grep.column", "true", "", &["grep", "-n", "token"]),
            ("grep.lineNumber", "true", "", &["grep", "token"]),
            ("grep.patternType", "fixed", "", &["grep", "-o", "-e", "tok.n", "-e", "k"]),
            ("column.ui", "always", "", &["branch"]),
            ("log.showRoot", "false", "", &["log", "--name-only", "--format=%s"]),
            ("i18n.logOutputEncoding", "ISO-8859-1", "", &log),
            ("diff.renames", "false", "", &changed),
            ("diff.renameLimit", "1", "", &changed),
            ("diff.relative", "true", "sub", &changed),
            ("diff.noprefix", "true", "", &text),
            ("diff.srcPrefix", "x/", "", &text),
            ("diff.dstPrefix", "y/", "", &text),
            ("status.renames", "false", "", &status),
            ("status.showUntrackedFiles", "no", "", &status),
        ];
        // The words about a signature come from a program that is named here; git for Windows starts no script by its path alone.
        let gpg = d.path().join("gpg");
        if cfg!(unix) {
            let says = "#!/bin/sh\ncat >/dev/null\necho 'Good signature' >&2\necho '[GNUPG:] GOODSIG 1 t'\n";
            paddock_testkit::exe::write_program(&gpg, says).unwrap();
            let commit = String::from_utf8(plain("no-setting", "", &["cat-file", "-p", "HEAD"])).unwrap();
            let (head, message) = commit.split_once("\n\n").unwrap();
            let seal = "gpgsig -----BEGIN PGP SIGNATURE-----\n \n x\n -----END PGP SIGNATURE-----";
            std::fs::write(d.path().join("commit"), format!("{head}\n{seal}\n\n{message}")).unwrap();
            let file = d.path().join("commit").display().to_string();
            let signed = String::from_utf8(plain("no-setting", "", &["hash-object", "-w", "-t", "commit", &file])).unwrap();
            make(&["tag", "signed", signed.trim()]);
            table.push(("log.showSignature", "true", "", &["log", "-1", "--format=%s", "signed"]));
        }
        let told: std::collections::BTreeSet<&str> = PLAIN.iter().map(|s| s.split_once('=').unwrap().0).collect();
        let tried: std::collections::BTreeSet<&str> = table.iter().map(|row| row.0).collect();
        let left: Vec<_> = told
            .symmetric_difference(&tried)
            .filter(|k| !k.starts_with("core.") && !k.starts_with("sparse.") && **k != "merge.renameLimit")
            .filter(|k| cfg!(unix) || **k != "log.showSignature")
            .collect();
        assert!(left.is_empty(), "each has a row, or a test of its own: {left:?}");
        for (n, (key, value, folder, args)) in table.into_iter().enumerate() {
            let home = format!("home{n}");
            let config = d.path().join(&home).join("home/.gitconfig");
            std::fs::create_dir_all(config.parent().unwrap()).unwrap();
            let (section, name) = key.split_once('.').unwrap();
            // Git reads a backslash in this file as the start of a sign.
            let (kit, gpg) = (paddock_testkit::process::GITCONFIG, gpg.display().to_string().replace('\\', "/"));
            std::fs::write(&config, format!("{kit}[gpg]\n\tprogram = {gpg}\n[{section}]\n\t{name} = {value}\n")).unwrap();
            let without = plain("no-setting", folder, args);
            assert_ne!(plain(&home, folder, args), without, "the control: {key} changes git {args:?}");
            let ours: Vec<&str> = plain_args().chain(args.iter().copied()).collect();
            assert_eq!(
                String::from_utf8_lossy(&plain(&home, folder, &ours)),
                String::from_utf8_lossy(&without),
                "{key}"
            );
        }
    }

    /// One side moves and renames two files, the other one changes them. With a person's limit of one a plain git loses the change.
    #[test]
    fn a_merge_finds_every_moved_file() {
        let d = tempfile::tempdir().unwrap();
        let repo = d.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let run = |args: &[&str]| {
            paddock_testkit::TestCommand::new_in("git", &d.path().join("home"))
                .current_dir(&repo)
                .args(args)
                .output()
                .unwrap()
        };
        let make = |args: &[&str]| assert!(run(args).status.success(), "{args:?}");
        let write = |name: &str, first: &str, last: &str| {
            let lines = name[name.len() - 1..].repeat(20) + "\n";
            std::fs::write(repo.join(name), format!("{first}\n{}{last}\n", lines.repeat(9))).unwrap();
        };
        make(&["init", "-q", "-b", "main"]);
        write("a", "first", "last");
        write("b", "first", "last");
        make(&["add", "."]);
        make(&["commit", "-q", "-m", "one"]);
        make(&["switch", "-q", "-c", "moved"]);
        for name in ["a", "b"] {
            make(&["mv", name, &format!("new-{name}")]);
            write(&format!("new-{name}"), "first", "other");
        }
        make(&["commit", "-q", "-a", "-m", "moved"]);
        make(&["switch", "-q", "main"]);
        write("a", "changed", "last");
        write("b", "changed", "last");
        make(&["commit", "-q", "-a", "-m", "changed"]);
        make(&["config", "merge.renameLimit", "1"]);
        let merge = ["merge-tree", "--write-tree", "main", "moved"];
        assert!(!run(&merge).status.success(), "the control: a plain git finds no moved file");
        let ours: Vec<&str> = plain_args().chain(merge).collect();
        let out = run(&ours);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    }

    /// A file monitor that always says "nothing changed" hides a changed file from a plain git. Ours looks by itself.
    #[cfg(unix)]
    #[test]
    fn a_file_monitor_is_not_believed() {
        let d = tempfile::tempdir().unwrap();
        let repo = d.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let run = |args: &[&str]| {
            let out = paddock_testkit::TestCommand::new_in("git", &d.path().join("home"))
                .current_dir(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap()
        };
        run(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "old").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "one"]);
        let quiet = d.path().join("quiet");
        paddock_testkit::exe::write_program(&quiet, "#!/bin/sh\nprintf 'token\\0'\n").unwrap();
        run(&["config", "core.fsmonitor", quiet.to_str().unwrap()]);
        run(&["update-index", "--fsmonitor"]);
        // The second look is the first one that relies on the monitor for every file.
        run(&["status", "--porcelain"]);
        run(&["status", "--porcelain"]);
        std::fs::write(repo.join("a.txt"), "new, and longer").unwrap();
        let status = ["status", "--porcelain"];
        assert_eq!(run(&status), "", "the control: a plain git believes the monitor");
        let ours: Vec<&str> = plain_args().chain(status).collect();
        assert_eq!(run(&ours), " M a.txt\n");
    }

    /// What git remembers in its index hides a change from a plain `status`. Ours looks at the files.
    #[cfg(unix)]
    #[test]
    fn what_git_remembers_is_not_believed() {
        use std::os::unix::fs::MetadataExt;
        // A time long ago: the index is younger, so git takes it for settled.
        let then = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let back = |path: &std::path::Path| paddock_env::file_time::set_modified(path, then).unwrap();
        type Git<'a> = &'a dyn Fn(&[&str]) -> String;
        // The setting, what a person has there, the change, and what `status` says of it.
        type Case<'a> = (&'a str, &'a str, &'a dyn Fn(&std::path::Path, Git), &'a str);
        let cases: [Case; 5] = [
            (
                "core.untrackedCache",
                "true",
                &|repo, git| {
                    // Whole seconds and as many entries as before: git's default build and a file system that counts none.
                    git(&["config", "core.checkStat", "minimal"]);
                    std::fs::write(repo.join(".git/info/exclude"), "ignored\n").unwrap();
                    std::fs::write(repo.join("ignored"), "").unwrap();
                    back(repo);
                    git(&["update-index", "--untracked-cache"]);
                    git(&["status", "--porcelain"]);
                    std::fs::remove_file(repo.join("ignored")).unwrap();
                    std::fs::write(repo.join("new.txt"), "").unwrap();
                    back(repo);
                },
                "?? new.txt\n",
            ),
            (
                "core.checkStat",
                "minimal",
                &|repo, _| {
                    // Both files are there at once, so they have two numbers.
                    std::fs::write(repo.join("other"), "new").unwrap();
                    back(&repo.join("other"));
                    std::fs::rename(repo.join("other"), repo.join("a.txt")).unwrap();
                },
                " M a.txt\n",
            ),
            (
                "core.trustctime",
                "false",
                &|repo, _| {
                    let file = repo.join("a.txt");
                    let changed = || file.metadata().unwrap().ctime();
                    let before = changed();
                    // Git compares whole seconds.
                    while changed() == before {
                        std::fs::write(&file, "new").unwrap();
                        back(&file);
                    }
                },
                " M a.txt\n",
            ),
            (
                "core.ignoreStat",
                "true",
                &|repo, git| {
                    std::fs::remove_file(repo.join("a.txt")).unwrap();
                    git(&["checkout", "-q", "HEAD", "--", "a.txt"]);
                    std::fs::write(repo.join("a.txt"), "longer").unwrap();
                },
                " M a.txt\n",
            ),
            (
                "sparse.expectFilesOutsideOfPatterns",
                "true",
                &|repo, git| {
                    git(&["sparse-checkout", "set", "--no-cone", "/nowhere/"]);
                    assert!(!repo.join("a.txt").try_exists().unwrap(), "the control: it is left out");
                    std::fs::write(repo.join("a.txt"), "longer").unwrap();
                },
                " M a.txt\n",
            ),
        ];
        for (key, value, change, says) in cases {
            // First every git is a plain one, then every git is ours.
            for ours in [false, true] {
                let d = tempfile::tempdir().unwrap();
                let repo = d.path().join("repo");
                std::fs::create_dir_all(&repo).unwrap();
                let git = |args: &[&str]| {
                    let out = paddock_testkit::TestCommand::new_in("git", &d.path().join("home"))
                        .current_dir(&repo)
                        .args(plain_args().filter(|_| ours))
                        .args(args)
                        .output()
                        .unwrap();
                    assert!(out.status.success(), "{key} {args:?}: {}", String::from_utf8_lossy(&out.stderr));
                    String::from_utf8(out.stdout).unwrap()
                };
                git(&["init", "-q", "-b", "main"]);
                std::fs::write(repo.join("a.txt"), "old").unwrap();
                back(&repo.join("a.txt"));
                git(&["add", "."]);
                git(&["commit", "-q", "-m", "one"]);
                git(&["config", key, value]);
                change(&repo, &git);
                let wanted = if ours { says } else { "" };
                assert_eq!(git(&["status", "--porcelain"]), wanted, "{key}={value}, ours: {ours}");
            }
        }
    }

    /// Whoever starts git, by its name or as whatever program it was given, tells it [`PLAIN`] before the caller's own words.
    #[test]
    fn every_git_is_told_the_plain_settings_first() {
        let call = crate::ci_tool::ToolCall::new("git").args(["grep", "x"]).command(&HashMap::new());
        let mut named = git();
        named.args(["grep", "x"]);
        let mut any = program("git");
        any.args(["grep", "x"]);
        let words: Vec<&str> = plain_args().chain(["grep", "x"]).collect();
        for cmd in [call, named, any] {
            assert_eq!(cmd.get_args().collect::<Vec<_>>(), words);
        }
        assert_eq!(program("npm").get_args().count(), 0);
        assert_eq!(crate::ci_tool::ToolCall::new("npm").command(&HashMap::new()).get_args().count(), 0);
    }

    /// Two parts start whatever program they are given. The git among them says itself what it was told.
    #[test]
    fn a_git_started_by_a_name_that_was_handed_on_is_told_them_too() {
        use crate::input_hash::Exec;
        use crate::packages::io::{Procs, RealProcs};
        let d = tempfile::tempdir().unwrap();
        let ask = ["config", "--get", "color.ui", "^false$"];
        assert_eq!(crate::input_hash::Real.run("git", &ask, d.path(), None).unwrap().trim(), "false");
        assert_eq!(RealProcs.capture("git", &ask, d.path()).unwrap().trim(), "false");
        assert_eq!(RealProcs.run_env("git", &ask, d.path(), &[]).unwrap().code, 0);
    }

    /// Whatever variable changes the answer, no git of ours has it, however it is started.
    #[test]
    fn no_git_of_ours_is_given_a_variable_that_changes_the_answer() {
        let call = crate::ci_tool::ToolCall::new("git").command(&HashMap::from([("GIT_EXTERNAL_DIFF".into(), "x".into())]));
        for name in ["GIT_DIR", "GIT_EXTERNAL_DIFF", "GIT_ATTR_SOURCE", "GIT_ICASE_PATHSPECS"] {
            for cmd in [&git(), &call] {
                let set = cmd.get_envs().find(|(k, _)| *k == name).map(|(_, v)| v);
                assert!(!matches!(set, Some(Some(_))), "{name}");
            }
            assert_eq!(git().get_envs().find(|(k, _)| *k == name).map(|(_, v)| v), Some(None), "{name}");
        }
    }

    #[test]
    fn a_command_loses_them_and_keeps_the_rest() {
        let mut cmd = paddock_proc::command("git");
        cmd.env("GIT_DIR", "/x").env("KEEP", "1");
        remove_from(&mut cmd);
        let envs: HashMap<_, _> = cmd
            .get_envs()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.is_some()))
            .collect();
        assert!(!envs["GIT_DIR"], "removed");
        assert!(envs["KEEP"]);
    }
}

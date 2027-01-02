//! The file and process half of `./dev packages publish`: the listings and the uploads. Every program starts through
//! [`Procs`], so a test can see the arguments and the environment of each without running cargo, and every output that could carry a credential passes through [`mask`].

use super::rules::{CrateInfo, REGISTRY_NAME, mask};
use paddock_secrets::Secret;
use std::path::Path;

/// What a started program leaves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    /// Its exit code (`-1` when a signal ended it).
    pub code: i32,
    /// Standard output and standard error, in that order.
    pub text: String,
}

/// How the publisher starts programs.
pub trait Procs {
    /// Runs and captures the output; a non-zero exit is an `Err` carrying the program's text.
    fn capture(&mut self, program: &str, args: &[&str], cwd: &Path) -> Result<String, String>;
    /// Runs with `env` added, and returns the exit code and the text whatever the code is.
    fn run_env(&mut self, program: &str, args: &[&str], cwd: &Path, env: &[(&str, &str)]) -> Result<Done, String>;
}

/// The real programs, started through `paddock_proc`.
pub struct RealProcs;

impl Procs for RealProcs {
    fn capture(&mut self, program: &str, args: &[&str], cwd: &Path) -> Result<String, String> {
        crate::test_cost::charge_argv("packages::RealProcs", program, args)?;
        if program == "git" {
            return crate::git::Git::new(cwd).text(args).map_err(|e| e.to_string());
        }
        let out = crate::git_env::program(program)
            .args(args)
            .current_dir(cwd)
            .output()
            .map_err(|e| format!("cannot start {program}: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(format!(
                "{program} {} failed ({}): {}",
                args.join(" "),
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }
    fn run_env(&mut self, program: &str, args: &[&str], cwd: &Path, env: &[(&str, &str)]) -> Result<Done, String> {
        let mut cmd = crate::git_env::program(program);
        cmd.args(args).current_dir(cwd);
        for (k, v) in env {
            cmd.env(k, v);
        }
        let out = cmd.output().map_err(|e| format!("cannot start {program}: {e}"))?;
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        Ok(Done {
            code: out.status.code().unwrap_or(-1),
            text,
        })
    }
}

/// Prints what a crate's package would hold.
pub fn list_crate(procs: &mut dyn Procs, c: &CrateInfo, crates_dir: &Path, out: &mut dyn FnMut(&str)) -> Result<(), String> {
    let text = procs.capture(
        "cargo",
        &["package", "-p", &c.name, "--list", "--allow-dirty", "--registry", REGISTRY_NAME],
        crates_dir,
    )?;
    let files: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
    let after = if c.deps.is_empty() {
        String::new()
    } else {
        format!("; after {}", c.deps.join(", "))
    };
    out(&format!("\ncrate {} {} ({} files{after})", c.name, c.version, files.len()));
    for f in files {
        out(&format!("  {f}"));
    }
    Ok(())
}

/// Publishes one crate with `cargo hakari publish` (which drops the dependency on the workspace-hack crate for the upload and puts it
/// back; that edits a manifest, so `--locked` cannot be passed: the run checks the lock file before anything is published). `--no-verify`: cargo's
/// verify build would run the build scripts of every dependency with the credential in their environment; publish.yml's gates job verifies.
pub fn publish_crate(
    procs: &mut dyn Procs,
    c: &CrateInfo,
    token: &Secret,
    crates_dir: &Path,
    out: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let done = procs.run_env(
        "cargo",
        &["hakari", "publish", "-p", &c.name, "--", "--no-verify", "--registry", REGISTRY_NAME],
        crates_dir,
        &[("CARGO_REGISTRIES_DECRYP7_TOKEN", token.expose())],
    )?;
    out(&mask(&done.text, &[token]));
    if done.code != 0 {
        return Err(format!("cargo publish {} failed (exit {})", c.name, done.code));
    }
    out(&format!("published crate {} {}", c.name, c.version));
    Ok(())
}

/// The crates `rows` skips although their files changed since the tag that published their number ([`rules::unbumped`]); `None` when the
/// checkout has no `v*` tag to compare with.
pub fn unbumped_crates(
    procs: &mut dyn Procs,
    root: &Path,
    rows: &[super::rules::Row],
) -> Result<Option<Vec<(super::rules::Row, String)>>, String> {
    use super::rules::{crate_trees, unbumped};
    let list = procs.capture("git", &["tag", "--list", "v[0-9]*", "--sort=version:refname"], root)?;
    let tags: Vec<&str> = list.lines().collect();
    if tags.is_empty() {
        return Ok(None);
    }
    let mut at = |commit: &str| -> Result<_, String> {
        let trees = procs.capture("git", &["ls-tree", "-r", "-t", commit, "crates/"], root)?;
        // git grep ends with an error when nothing matches, and v0.1.0 had a workspace without a crate: its own manifest always matches.
        let versions = procs.capture(
            "git",
            &[
                "grep",
                "-e",
                "^version = ",
                "-e",
                "^\\[workspace",
                commit,
                "--",
                "crates/Cargo.toml",
                "crates/*/Cargo.toml",
            ],
            root,
        )?;
        crate_trees(&trees, &versions)
    };
    let head = at("HEAD")?;
    // per-item: two calls for each v* tag, of which there is one a release
    let before = tags
        .iter()
        .map(|t| Ok((t.to_string(), at(t)?)))
        .collect::<Result<Vec<_>, String>>()?;
    Ok(Some(
        unbumped(rows, &head, &before).into_iter().map(|(r, t)| (r.clone(), t)).collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::super::rules::{ALREADY_PUBLISHED, Row};
    use super::*;
    use crate::git_played::recorded::{self, Piece};
    use crate::git_played::{MockStart, Order, Played};
    use paddock_proc::{Outcome, Output};
    use std::cell::Cell;
    use std::rc::Rc;

    fn row() -> Row {
        Row {
            name: "a".into(),
            version: "1.0.0".into(),
            action: "skip",
            reason: ALREADY_PUBLISHED.into(),
        }
    }

    /// A repository with one crate: `a` came up with v0.9.0, and its file changed after that.
    fn repository(dir: &Path, _: &Path) {
        let git = |args: &[&str]| {
            let out = crate::git_env::git()
                .args(["-c", "user.name=t", "-c", "user.email=t@invalid", "-c", "commit.gpgsign=false"])
                .args(args)
                .current_dir(dir)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(dir.join("crates/a")).unwrap();
        std::fs::write(dir.join("crates/Cargo.toml"), "[workspace]\n").unwrap();
        std::fs::write(dir.join("crates/a/Cargo.toml"), "version = \"1.0.0\"\n").unwrap();
        for (text, tag) in [("one\n", "v0.9.0"), ("two\n", "v0.10.0")] {
            std::fs::write(dir.join("crates/a/lib.rs"), text).unwrap();
            git(&["add", "."]);
            git(&["commit", "-q", "-m", tag]);
            git(&["tag", tag]);
        }
    }

    /// No planned end of any call is "no crate changed" or "no tag to compare with".
    fn unbumped_piece(test: fn(&Piece<'_, std::path::PathBuf>)) {
        // Only read, so every run may have the same one.
        let made = paddock_testkit::git_fixture::template("unbumped-crates", "one crate with two tags", repository);
        test(&Piece {
            file: "unbumped",
            new: &|_| made.clone(),
            folders: &|root| vec![(root.clone(), "<root>")],
            work: &|root| format!("{:?}", unbumped_crates(&mut RealProcs, root, &[row()])),
            judge: &|plan, _, said| match plan {
                None => assert!(said.starts_with("Ok(Some([(Row") && said.contains("\"v0.9.0\""), "{said}"),
                Some(_) => assert!(said.starts_with("Err("), "{plan:?}: {said}"),
            },
        });
    }

    #[test]
    fn no_bad_end_of_git_hides_a_changed_crate() {
        unbumped_piece(recorded::replayed);
    }

    #[test]
    fn real_no_bad_end_of_git_hides_a_changed_crate() {
        unbumped_piece(recorded::real);
    }

    /// What the real git answered to exactly these words.
    fn recorded(words: &[String]) -> String {
        let calls = recorded::load("unbumped").whole;
        let call = calls.into_iter().find(|c| c.order.words == words);
        call.and_then(|c| c.said)
            .unwrap_or_else(|| panic!("nobody recorded git {words:?}"))
            .out
    }

    /// How a call ends, given its words.
    type Ending = fn(&[String]) -> Result<Output, String>;

    /// The check with git's recorded answers, but for the call `bad`, which ends as `how` says. And how many calls came.
    #[allow(clippy::type_complexity, reason = "the answer of the function under test")]
    fn asked(bad: Option<usize>, how: Ending) -> (Result<Option<Vec<(Row, String)>>, String>, usize) {
        let calls = Rc::new(Cell::new(0));
        let mut git = MockStart::new();
        let count = calls.clone();
        git.expect_start().returning_st(move |o: &Order| {
            let number = count.get();
            count.set(number + 1);
            if bad == Some(number) {
                how(&o.words)
            } else {
                Ok(Output::fake(Outcome::fake_exit(0), &recorded(&o.words), ""))
            }
        });
        let _played = Played::new(git);
        let found = unbumped_crates(&mut RealProcs, Path::new("no such folder"), &[row()]);
        (found, calls.get())
    }

    /// Two answers that git gives by itself: a search without a hit, and one that left a file out.
    #[test]
    fn a_search_that_finds_less_hides_no_changed_crate() {
        let (found, calls) = asked(None, |_| unreachable!());
        let found = found.unwrap().unwrap();
        assert_eq!((found.len(), found[0].1.as_str(), calls), (1, "v0.9.0", 7));
        let ends: [(&str, Ending); 2] = [
            ("finds nothing", |_| Ok(Output::fake(Outcome::fake_exit(1), "", ""))),
            // Recorded of `git grep` with the object of the manifest taken away.
            ("leaves a file out", |w| {
                let without = recorded(w)
                    .lines()
                    .filter(|l| !l.contains("crates/a/"))
                    .map(|l| format!("{l}\n"))
                    .collect::<String>();
                let said = "error: 'HEAD:crates/a/Cargo.toml': unable to read 62e0a2cc0adc118392e4855d5a94c2568129eeba\n";
                Ok(Output::fake(Outcome::fake_exit(0), &without, said))
            }),
        ];
        for (what, how) in ends {
            for at in 0..calls {
                let (found, came) = asked(Some(at), how);
                assert!(found.is_err(), "call {at} {what}: {found:?}");
                assert_eq!(came, at + 1, "call {at} {what}: nothing is asked after it");
            }
        }
    }

    /// The same without git's warning: the list and the search don't fit together.
    #[test]
    fn a_crate_that_only_the_list_has_is_no_crate_less() {
        for at in [2, 4, 6] {
            let (found, _) = asked(Some(at), |w| {
                let only_the_workspace: String = recorded(w).lines().take(1).map(|l| format!("{l}\n")).collect();
                Ok(Output::fake(Outcome::fake_exit(0), &only_the_workspace, ""))
            });
            assert!(found.unwrap_err().contains("crates/a/Cargo.toml"), "call {at}");
        }
    }
}

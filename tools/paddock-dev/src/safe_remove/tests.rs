//! The one removal's own tests; the table of its questions is asked through git in `tests/it/worktree/removal_rules.rs`.

use super::*;
use crate::disk::record::Record;

/// What the removal says about a recorded folder.
fn check_with(p: &Path, roots: &[PathBuf], processes: ProcessFolders) -> Result<Fate, Reason> {
    check_kind(&Kind::Recorded, p, roots, &Seen::with(processes))
}

fn recorded(root: &Path, name: &str) -> PathBuf {
    let p = root.join(name);
    std::fs::create_dir_all(&p).unwrap();
    record::write(&p, &Record::new(record::Kind::Build, "implementer:t")).unwrap();
    p
}

fn roots(d: &tempfile::TempDir) -> Vec<PathBuf> {
    vec![d.path().join("root")]
}

/// What a removal did, as a dry run says it; one that is not all done is an error.
fn fate(done: Removed) -> Result<Fate, Reason> {
    match done.did {
        Did::Deleted => Ok(Fate::Deleted),
        Did::SetAside(_) => Ok(Fate::SetAside),
        Did::Partly(rest) => Err(rest.to_string()),
    }
}

fn setup() -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("root");
    std::fs::create_dir_all(&root).unwrap();
    (d, root)
}

/// The guard of the guards (ER-14): on 25 December 2026 a unit test of `disk clean` reached the repository it stood in and set seven real
/// worktrees aside. The folder named here does not exist, so nothing could go without the guard either.
#[test]
fn a_unit_test_removes_nothing_outside_the_temp_folder() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("no-such-folder");
    let roots = [Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()];
    let got = remove_kind(&Kind::Recorded, &here, &roots, &Seen::with(Ok(vec![]))).and_then(fate);
    assert!(got.as_ref().is_err_and(|e| e.contains("this is a unit test")), "{got:?}");
    let item = aside::Item {
        home: here.clone(),
        id: "x-1".into(),
        state: aside::State::Left(None),
    };
    assert!(aside::back(&item, None).is_err_and(|e| e.contains("this is a unit test")));
    let finished = aside::finish(&item, &Seen::with(Ok(vec![])), true);
    assert!(
        matches!(&finished, aside::Finished::Kept(e) if e.contains("this is a unit test")),
        "{finished:?}"
    );
    // Nor does it write into a note there: it would begin somebody's week.
    let waits = aside::Item {
        state: aside::State::Waits(aside::Note::default(), here.join("x")),
        ..item
    };
    assert_eq!(aside::named(vec![waits.clone()], 1), [waits]);
}

/// The calling process's own folder is deleted where it is; one without a record is not taken for its own.
#[test]
fn a_folder_of_the_process_itself_is_deleted_and_needs_its_record() {
    let (d, root) = setup();
    let p = recorded(&root, "x");
    std::fs::write(p.join("blob"), b"x").unwrap();
    let got = remove_own(&p, &roots(&d));
    if cfg!(windows) {
        // It is deleted where it is, so no rename asks, and what processes use is not known there: it stays, as it always did.
        assert!(got.as_ref().is_err_and(|e| e.contains("not known")) && p.is_dir(), "{got:?}");
    } else {
        assert_eq!(got, Ok(()));
        assert!(!p.exists());
    }
    assert!(!root.join(aside::DIR).exists());
    let bare = root.join("bare");
    std::fs::create_dir_all(&bare).unwrap();
    for got in [remove_own(&bare, &roots(&d)), check_with(&bare, &roots(&d), Ok(vec![])).map(|_| ())] {
        assert!(
            got.as_ref().is_err_and(|e| e.contains("no owner record")) && bare.is_dir(),
            "{got:?}"
        );
    }
}

/// The closed list is asked before the slow questions. What somebody writes meanwhile is on no list: it must not go with the folder.
#[cfg(unix)]
#[test]
fn a_file_written_while_the_questions_are_asked_is_not_deleted_with_the_build_folder() {
    let root_of = |d: &tempfile::TempDir| paddock_env::winpath::real(d.path()).unwrap().join("root");
    let then = std::time::SystemTime::now() - Duration::from_secs(20 * 86_400);
    for agent in [false, true] {
        let (d, _) = setup();
        let root = root_of(&d);
        let p = recorded(&root, "target");
        std::fs::write(p.join("CACHEDIR.TAG"), "Signature").unwrap();
        if agent {
            std::fs::remove_file(record::path_of(&p)).unwrap();
            paddock_testkit::file_time::set_folder_time(&p.join("CACHEDIR.TAG"), then);
            paddock_testkit::file_time::set_folder_time(&p, then);
        }
        let write = || std::fs::write(p.join("REPORT.md"), "the only one").unwrap();
        let open = || Ok(Vec::new());
        let seen = Seen {
            looked: &write,
            open: &open,
            ..Seen::with(Ok(vec![]))
        };
        let kind = if agent { Kind::AgentBuild { root: &root } } else { Kind::Recorded };
        let got = remove_kind(&kind, &p, std::slice::from_ref(&root), &seen).and_then(fate);
        let mut stack = vec![root.clone()];
        let mut there = false;
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                there |= e.file_name() == "REPORT.md";
                if e.path().is_dir() {
                    stack.push(e.path());
                }
            }
        }
        assert!(there, "agent {agent}: {got:?}");
        assert_ne!(got, Ok(Fate::Deleted), "agent {agent}");
    }
}

#[test]
fn a_folder_outside_every_root_or_a_root_itself_is_never_removed() {
    let (d, root) = setup();
    let outside = recorded(d.path(), "elsewhere");
    assert!(check_with(&outside, &roots(&d), Ok(vec![])).unwrap_err().contains("allowed root"));
    record::write(&root, &Record::new(record::Kind::Build, "x")).unwrap();
    assert!(check_with(&root, &roots(&d), Ok(vec![])).unwrap_err().contains("allowed root"));
    assert!(outside.is_dir() && root.is_dir());
}

#[test]
fn a_root_that_is_a_drive_root_or_the_home_folder_or_above_it_allows_nothing() {
    let (d, root) = setup();
    let inside = recorded(&root, "build");
    let r = |roots: &[PathBuf], home: Option<&Path>| under_root(&inside, roots, home);
    assert!(r(std::slice::from_ref(&root), None).is_ok(), "a proper root allows its children");
    assert!(r(&[PathBuf::from("/")], None).unwrap_err().contains("allowed root"), "a drive root");
    assert!(
        r(std::slice::from_ref(&d.path().to_path_buf()), Some(&root))
            .unwrap_err()
            .contains("allowed root"),
        "above the home folder"
    );
    assert!(
        r(std::slice::from_ref(&root), Some(&root)).unwrap_err().contains("allowed root"),
        "the home folder itself"
    );
    assert!(
        r(
            std::slice::from_ref(&root),
            Some(&paddock_testkit::path::abs(["elsewhere", "home"]))
        )
        .is_ok(),
        "a home folder elsewhere"
    );
}

#[test]
fn names_and_drives_compare_as_the_file_system_does_in_the_root_check() {
    // Containment is `strictly_under` under the host's rules: the folding itself is tested in guard.rs for both OS spellings.
    let (_d, root) = setup();
    let inside = recorded(&root, "build");
    assert_eq!(strictly_under(&root, &inside, Rules::host()), Ok(true));
    assert_eq!(strictly_under(&root, &root, Rules::host()), Ok(false));
}

#[cfg(unix)]
#[test]
fn a_symlink_is_never_followed_neither_as_the_folder_nor_in_its_path() {
    let (d, root) = setup();
    let real = recorded(d.path(), "real-outside");
    std::os::unix::fs::symlink(&real, root.join("link")).unwrap();
    assert!(
        check_with(&root.join("link"), &roots(&d), Ok(vec![]))
            .unwrap_err()
            .contains("symlink")
    );
    // A folder reached through a symlinked parent that leads out of the root.
    std::fs::create_dir_all(d.path().join("other/inner")).unwrap();
    record::write(&d.path().join("other/inner"), &Record::new(record::Kind::Build, "x")).unwrap();
    std::os::unix::fs::symlink(d.path().join("other"), root.join("hop")).unwrap();
    let e = check_with(&root.join("hop/inner"), &roots(&d), Ok(vec![])).unwrap_err();
    assert!(e.contains("symlink") || e.contains("allowed root"), "{e}");
    assert!(real.is_dir() && d.path().join("other/inner").is_dir());
}

#[test]
fn a_process_inside_or_an_unreadable_process_list_refuses() {
    let (d, root) = setup();
    let p = recorded(&root, "busy");
    let inside = vec![p.join("sub")];
    assert!(check_with(&p, &roots(&d), Ok(inside)).unwrap_err().contains("current folder"));
    let e = check_with(&p, &roots(&d), Err("no /proc".into())).unwrap_err();
    assert!(e.contains("process list cannot be read") && e.contains("no /proc"), "{e}");
    assert!(p.is_dir());
}

#[test]
fn a_walk_that_hits_its_limit_refuses_instead_of_guessing() {
    let (d, root) = setup();
    let p = recorded(&root, "big");
    for n in 0..20 {
        std::fs::write(p.join(format!("f{n}")), b"x").unwrap();
    }
    let seen = Seen {
        walk: (WALK_LIMIT, 5),
        ..Seen::with(Ok(vec![]))
    };
    let e = check_kind(&Kind::Recorded, &p, &roots(&d), &seen).unwrap_err();
    assert!(e.contains("took too long"), "{e}");
}

/// The folder itself is one too; a folder that has only two of a git folder's names is none.
#[test]
fn a_repository_is_found_at_any_depth_with_a_working_copy_or_without() {
    let seen = Seen::with(Ok(vec![]));
    for (files, found) in [
        (&["a/b/c/.git/HEAD"][..], Some("a/b/c")),
        (&["a/x/.git"], Some("a/x")),
        (&[".git/HEAD"], Some("")),
        (&["a/m/HEAD", "a/m/objects/x", "a/m/refs/x"], Some("a/m")),
        (&["a/m/HEAD", "a/m/refs/x"], None),
    ] {
        let (_d, root) = setup();
        for f in files {
            std::fs::create_dir_all(root.join(f).parent().unwrap()).unwrap();
            std::fs::write(root.join(f), "x").unwrap();
        }
        let got = no_repository(&root, false, &seen);
        match found {
            None => assert_eq!(got, Ok(()), "{files:?}"),
            Some(at) => {
                let at = at.split('/').filter(|p| !p.is_empty()).fold(root.clone(), |d, p| d.join(p));
                let named = |e: &Reason| e.contains(&format!("({})", at.display()));
                assert!(got.as_ref().is_err_and(named), "{files:?}: {got:?}");
            }
        }
        assert_eq!(
            no_repository(&root, true, &seen).is_ok(),
            found.is_none_or(str::is_empty),
            "{files:?}"
        );
    }
}

/// Lines of a source file's TEST code (its `#[cfg(test)]` items, read item by item) that call the real process scan: `real_process_folders`, or
/// `lsof` as a program, without a `// conformance: real-scan — <reason>` comment on the line or the one before. Only the line numbers.
/// The scan is `lsof` on macOS and took 60 s and more under load (train 16), so a test uses the seam ([`crate::worktree::procs`]) or says why not.
fn real_scan_lines(text: &str) -> Vec<usize> {
    let tests = crate::check::lex::rust::only_test_items(text);
    let lines: Vec<&str> = tests.lines().collect();
    let needle = [concat!("real_", "process_folders("), concat!("\"l", "sof\"")];
    (0..lines.len())
        .filter(|&i| needle.iter().any(|n| lines[i].contains(n)))
        .filter(|&i| !lines[i].trim_start().starts_with("//"))
        .filter(|&i| {
            let exempt = |l: &str| l.contains("conformance: real-scan") && l.contains('—');
            !(exempt(lines[i]) || i > 0 && exempt(lines[i - 1]))
        })
        .map(|i| i + 1)
        .collect()
}

/// No test module in the crate calls the real process scan unless it says why (the seam: `worktree::procs::process_folders` is empty
/// in this crate's unit tests). The control: the same text with the exemption removed is found, and the scan's own definition and its
/// one exempt test are not.
#[test]
fn no_source_file_calls_the_real_process_scan_in_a_test() {
    fn rs(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                rs(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rs(&src, &mut files);
    assert!(files.len() > 50, "the scan read {} files: wrong folder?", files.len());
    let mut bad = Vec::new();
    for f in &files {
        for n in real_scan_lines(&std::fs::read_to_string(f).unwrap()) {
            bad.push(format!("{}:{n}", f.strip_prefix(&src).unwrap().display()));
        }
    }
    assert!(
        bad.is_empty(),
        "a test calls the real process scan (lsof): use worktree::procs::process_folders, or add `// conformance: real-scan — <why>`: {bad:?}"
    );
    // Positive control: the exempt test of the scan itself is found once its reason is taken away.
    let procs = std::fs::read_to_string(src.join("worktree/procs.rs")).unwrap();
    assert!(real_scan_lines(&procs).is_empty());
    let without = procs.replace("conformance: real-scan", "reason");
    assert!(
        !real_scan_lines(&without).is_empty(),
        "the check does not see a test that calls the real scan"
    );
    let call = concat!("real_", "process_folders()");
    let sample = format!("fn x() {{}}\n#[cfg(test)]\nmod t {{\n    fn a() {{ let _ = {call}; }}\n}}\n");
    assert_eq!(real_scan_lines(&sample), [4]);
    let exempt = sample.replace("fn a()", "// conformance: real-scan — the scan's own test\n    fn a()");
    assert!(real_scan_lines(&exempt).is_empty());
}

#[cfg(unix)]
mod worktree_row {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        assert!(crate::git::git_text(dir, args).is_some(), "git {args:?} in {dir:?}");
    }

    /// Review P2-4: the table's row is what the questions come from, not a second copy of it beside them.
    #[test]
    fn the_worktree_row_decides_which_questions_are_asked() {
        let d = tempfile::tempdir().unwrap();
        let base = paddock_env::winpath::real(d.path()).unwrap();
        let primary = base.join("primary");
        std::fs::create_dir_all(&primary).unwrap();
        git(&primary, &["init", "-q", "-b", "main"]);
        paddock_testkit::git_fixture::lf_only(&primary);
        git(
            &primary,
            &[
                "-c",
                "user.email=t@t",
                "-c",
                "user.name=t",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "one",
            ],
        );
        let dir = base.join("w");
        git(&primary, &["worktree", "add", "-q", "--detach", dir.to_str().unwrap()]);
        git(&primary, &["worktree", "lock", "--reason", "mine", dir.to_str().unwrap()]);
        std::fs::write(dir.join("new"), "x").unwrap();
        let repo = Repo::discover(&primary).unwrap();
        OwnerStore::open(&repo.common_dir)
            .update(|m| m.claim(&key(&dir), "agent-1", "", "2026-01-01T00:00:00Z"))
            .unwrap();
        // Locked and claimed, worked in and holding an uncommitted file: each column of the row asks about one of them.
        let seen = Seen::with(Ok(vec![dir.clone()]));
        let none = rules::Rule {
            age: None,
            holder: false,
            current_folder: false,
            open_files: false,
            repositories: false,
        };
        let linked = Linked {
            repo,
            allow: Allow::default(),
        };
        let ask = |rule| worktree_questions(&dir, &linked, &seen, rule);
        assert_eq!(ask(none), Ok(()));
        for (column, rule, word) in [
            ("holder", rules::Rule { holder: true, ..none }, "locked"),
            (
                "current folder",
                rules::Rule {
                    current_folder: true,
                    ..none
                },
                "current folder",
            ),
            (
                "age",
                rules::Rule {
                    age: Some(rules::IDLE),
                    ..none
                },
                "in the last 7 days",
            ),
            (
                "repositories",
                rules::Rule {
                    repositories: true,
                    ..none
                },
                "uncommitted",
            ),
        ] {
            let got = ask(rule);
            assert!(got.as_ref().is_err_and(|e| e.contains(word)), "{column}: {got:?}");
        }
    }
}

#[cfg(unix)]
mod listed_entries {
    use super::*;

    /// Everything at and below `path` as old as 20 days; a link is left.
    fn age(path: &Path) {
        let Ok(meta) = std::fs::symlink_metadata(path) else { return };
        if meta.is_symlink() {
            return;
        }
        if meta.is_dir() {
            for e in std::fs::read_dir(path).unwrap().flatten() {
                age(&e.path());
            }
        }
        let then = std::time::SystemTime::now() - Duration::from_secs(20 * 86_400);
        paddock_testkit::file_time::set_folder_time(path, then);
    }

    struct Asked {
        path: PathBuf,
        processes: ProcessFolders,
        open: Result<Vec<PathBuf>, String>,
    }

    /// The temp entry and agent build rows, one line per question: each fails only that one.
    #[test]
    fn every_question_of_a_temp_entry_and_an_agent_build_keeps_it() {
        let d = tempfile::tempdir().unwrap();
        let root = paddock_env::winpath::real(d.path()).unwrap().join("listed");
        let decl = crate::disk::temp::declared().unwrap();
        type Break = fn(&Path, &mut Asked);
        let rows: [(&str, &str, Break, &str); 10] = [
            (
                "temp",
                "ours: a declared name",
                |root, a| a.path = root.join("someone-elses"),
                "no declared prefix",
            ),
            (
                "temp",
                "ours: directly in the folder",
                |_, a| a.path = a.path.join("tmp/paddock-inner"),
                "not directly in",
            ),
            (
                "temp",
                "age",
                |_, a| std::fs::write(a.path.join("debug/now"), "x").unwrap(),
                "written in the last",
            ),
            (
                "temp",
                "process",
                |_, a| a.processes = Ok(vec![a.path.join("debug")]),
                "current folder",
            ),
            (
                "temp",
                "open file",
                |_, a| a.open = Ok(vec![a.path.join("debug/f")]),
                "folder or file inside",
            ),
            (
                "agent",
                "ours: directly in the folder",
                |_, a| a.path = a.path.join("debug"),
                "not directly in",
            ),
            (
                "agent",
                "age",
                |_, a| std::fs::write(a.path.join("debug/now"), "x").unwrap(),
                "written in the last",
            ),
            (
                "agent",
                "unknown processes",
                |_, a| a.processes = Err("no list".into()),
                "cannot be read",
            ),
            (
                "agent",
                "repository",
                |_, a| {
                    let clone = a.path.join("debug/clone");
                    assert!(crate::git::git_text(&a.path, &["init", "-q", clone.to_str().unwrap()]).is_some());
                    age(&a.path);
                },
                "a git repository lies in it",
            ),
            (
                "agent",
                "more than cargo makes",
                |_, a| {
                    std::fs::write(a.path.join("REPORT.md"), "x").unwrap();
                    age(&a.path);
                },
                "more than cargo makes",
            ),
        ];
        let ask = |class: &str, path: &Path, a: &Asked| {
            let kind = match class {
                "temp" => Kind::TempEntry { root: &root, decl: &decl },
                _ => Kind::AgentBuild { root: &root },
            };
            let open = || a.open.clone();
            let seen = Seen {
                open: &open,
                ..Seen::with(a.processes.clone())
            };
            remove_kind(&kind, path, &[], &seen).and_then(fate)
        };
        let made = || {
            let _ = std::fs::remove_dir_all(&root);
            let path = root.join("paddock-entry");
            std::fs::create_dir_all(path.join("debug")).unwrap();
            std::fs::create_dir_all(path.join("tmp/paddock-inner")).unwrap();
            std::fs::write(path.join("CACHEDIR.TAG"), "Signature").unwrap();
            std::fs::write(path.join("debug/f"), "x").unwrap();
            std::fs::create_dir_all(root.join("someone-elses")).unwrap();
            age(&root);
            Asked {
                path,
                processes: Ok(Vec::new()),
                open: Ok(Vec::new()),
            }
        };
        for (class, question, break_it, word) in rows {
            let mut a = made();
            break_it(&root, &mut a);
            let got = ask(class, &a.path, &a);
            assert!(
                got.as_ref().is_err_and(|e| e.contains(word)) && a.path.exists(),
                "{class} / {question}: {got:?}"
            );
        }
        // The controls: a folder, an old file and a link go; what a link points at is not looked at and stays.
        for class in ["temp", "agent"] {
            let a = made();
            assert_eq!(ask(class, &a.path, &a), Ok(Fate::Deleted), "{class}");
            assert!(!a.path.exists(), "{class}");
        }
        let a = made();
        let (file, link) = (root.join("paddock-file"), root.join("paddock-link"));
        std::fs::write(&file, "x").unwrap();
        age(&file);
        std::os::unix::fs::symlink(&a.path, &link).unwrap();
        // A link's time cannot be set back, so it is asked from 30 days on.
        let later = |path: &Path| {
            let kind = Kind::TempEntry { root: &root, decl: &decl };
            let open = || Ok(Vec::new());
            let seen = Seen {
                open: &open,
                now: crate::worktree::note::now_secs() + 30 * 86_400,
                // Something works in what the link points at, which the link's removal does not touch.
                ..Seen::with(Ok(vec![a.path.clone()]))
            };
            remove_kind(&kind, path, &[], &seen).and_then(fate)
        };
        assert_eq!(later(&file), Ok(Fate::SetAside));
        assert_eq!(later(&link), Ok(Fate::SetAside));
        assert!(!file.exists() && std::fs::symlink_metadata(&link).is_err());
        assert!(a.path.join("debug/f").is_file(), "behind the link");
    }
}

//! `./dev run`, and this program under the names it answers to (`paddock_run::program`): what the crate's own tests cannot see, the wiring of
//! this tool.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_testkit::{Actions, StandIn};
use std::path::{Path, PathBuf};

/// A folder with a stand-in tool `built` that prints its arguments and what it was handed, and ends with 3.
fn tool(at: &Path, name: &str) -> PathBuf {
    std::fs::create_dir_all(at).unwrap();
    let says = "{args} held={env:DEVKIT_RUN_HELD} tmp={env:TMPDIR} dt={env:PADDOCK_DEV_TARGETS} rust={env:RUSTUP_TOOLCHAIN}\n";
    let tool = StandIn::new(at, name)
        .answers(Actions::new().stdout_with(says).exit(3))
        .install()
        .unwrap();
    tool.program().to_path_buf()
}

fn dev(cwd: &Path, dev_targets: &Path, args: &[&str]) -> (i32, String, String) {
    let out = crate::dev_bin::command()
        .args(args)
        .current_dir(cwd)
        .env("PADDOCK_DEV_TARGETS", dev_targets)
        // As `dev` hands it to this tool where it goes around a half-made compiler.
        .env("RUSTUP_TOOLCHAIN", "/of/dev")
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code().unwrap(), text(&out.stdout), text(&out.stderr))
}

/// The view of what runs says which typed commands it cannot show, so nobody takes one that is missing there for one that never ran.
#[test]
fn the_view_says_which_typed_commands_are_not_on_record() {
    let d = tempfile::tempdir().unwrap();
    let (dt, fronts, others) = (d.path().join("dt"), d.path().join("fronts"), d.path().join("others"));
    tool(&others, "cargo");
    tool(&others, "npm");
    let (code, _, err) = dev(d.path(), &dt, &["run", "front", "install", fronts.to_str().unwrap(), "cargo"]);
    assert_eq!(code, 0, "{err}");
    let said = |path: &[&Path], front: &str| {
        let out = crate::dev_bin::command()
            .args(["runs", "watch", "--once", "--no-ci"])
            .current_dir(d.path())
            .env("PADDOCK_DEV_TARGETS", &dt)
            .env("DEVKIT_RECORD", "1")
            .env("DEVKIT_FRONT", front)
            .env("PATH", std::env::join_paths(path).unwrap())
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let both = said(&[&fronts, &others], "on");
    assert!(both.contains("on record, unless they are called by a path: cargo\n"), "{both}");
    assert!(both.contains("not on record, also when a script starts them: npm"), "{both}");
    let none = said(&[&others, &fronts], "on");
    assert!(none.contains("Next: `./dev run front install <folder>`"), "{none}");
    let off = said(&[&fronts, &others], "off");
    assert!(off.contains("none is recorded: the front is switched off here"), "{off}");
    std::fs::write(d.path().join(".devkit-front-off"), "").unwrap();
    let off = said(&[&fronts, &others], "on");
    assert!(off.contains("none is recorded: the front is switched off here"), "{off}");
}

/// The options stand before `--`, the command behind it is not read, not even an option this tool knows; its exit code is the tool's, and what
/// `run` keeps lies in the dev-targets folder.
#[test]
fn a_command_runs_with_its_exit_code_and_its_log_in_the_dev_targets_folder() {
    let d = tempfile::tempdir().unwrap();
    let built = tool(d.path(), "built").display().to_string();
    let dt = d.path().join("dt");
    for line in [
        vec!["run", "--name", "one", "--", &built, "--json", "--help", "--", "x"],
        // The earlier name, with an option that has no effect any more, and with the command as it was typed there: without the two dashes.
        vec!["throttle", "run", "--high", "one", "--", &built, "--json", "--help", "--", "x"],
        vec!["throttle", "--stall", "60", &built, "--json", "--help", "--", "x"],
    ] {
        let (code, out, err) = dev(d.path(), &dt, &line);
        assert_eq!(code, 3, "{line:?}: {out}{err}");
        assert!(
            out.contains("--json --help -- x held=") && !out.contains("held= "),
            "{line:?}: {out}"
        );
        assert!(out.contains(&format!("dt={} rust=/of/dev", dt.display())), "{line:?}: {out}");
        assert_eq!(err.contains("is now `./dev run"), line[0] == "throttle", "{line:?}: {err}");
        assert_eq!(err.contains("--high"), line.contains(&"--high"), "{line:?}: {err}");
    }
    let logs = |name: &str| {
        std::fs::read_dir(dt.join("runs").join(name))
            .into_iter()
            .flatten()
            .flatten()
            .count()
    };
    assert!(
        logs("one") >= 2 && logs("built") >= 1,
        "the log's folder is the name, else the program's"
    );
    assert!(paddock_testkit::path::is_dir(dt.join("run")), "the state folder");
    let (code, out, _) = dev(d.path(), &dt, &["run", "dir"]);
    assert_eq!((code, out.trim()), (0, dt.join("run").to_str().unwrap()));
}

/// The compile cache's server is up before the command of a typed step starts, so no compile of the step starts one below it. Where no
/// sccache is installed the step runs without a word about it.
#[cfg(unix)]
#[test]
fn a_typed_step_starts_after_the_compile_caches_server() {
    let (order, said) = typed_step(true);
    assert_eq!(order, "server\nstep\n", "{said}");
    let (order, said) = typed_step(false);
    assert_eq!(order, "step\n", "{said}");
    assert!(!said.contains("sccache"), "{said}");
}

/// What a typed step did in which order, and what was said, with a stand-in sccache `installed` or none.
#[cfg(unix)]
fn typed_step(installed: bool) -> (String, String) {
    let d = tempfile::tempdir().unwrap();
    let repo = d.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    paddock_dev::git::Git::new(&repo).text(&["init", "-q"]).unwrap();
    let order = d.path().join("order").display().to_string();
    let at = d
        .path()
        .join("home/tools/sccache")
        .join(paddock_dev::ci_setup_rust::SCCACHE_VERSION);
    if installed {
        std::fs::create_dir_all(&at).unwrap();
        StandIn::new(&at, "sccache")
            .stdout(&format!("sccache {}", paddock_dev::ci_setup_rust::SCCACHE_VERSION))
            .when_args(&["--start-server"], Actions::new().appends_with(&order, "server\n"))
            .install()
            .unwrap();
    }
    let step = StandIn::new(d.path(), "built")
        .answers(Actions::new().appends_with(&order, "step\n"))
        .install()
        .unwrap();
    let port = paddock_testkit::net::HeldPort::refusing();
    let out = crate::dev_bin::command()
        .args(["run", "--"])
        .arg(step.program())
        .current_dir(&repo)
        .env("PADDOCK_DEV_TARGETS", d.path().join("dt"))
        // The wrapper is on, with a home, a cache folder and a port of the test's own: never the machine's server.
        .env(crate::dev_bin::OFF.0, "on")
        .env("PADDOCK_DEV_HOME", d.path().join("home"))
        .env("PADDOCK_SCCACHE_BACKEND", "local")
        .env("SCCACHE_DIR", d.path().join("cache"))
        .env("SCCACHE_SERVER_PORT", port.port().to_string())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    (std::fs::read_to_string(&order).unwrap(), said.into_owned())
}

/// A step in a repository that git cannot read runs, and what it goes without is said once.
#[test]
fn a_worktree_that_is_not_known_is_said_once() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join(".git"), "no git file").unwrap();
    let step = tool(&d.path().join("bin"), "built");
    let (code, _, err) = dev(d.path(), &d.path().join("dt"), &["run", "--", step.to_str().unwrap()]);
    assert_eq!(code, 3, "{err}");
    assert_eq!(err.matches("without the folders of its worktree").count(), 1, "{err}");
}

#[test]
fn a_line_that_is_none_and_a_name_that_is_gone_say_what_to_type() {
    let d = tempfile::tempdir().unwrap();
    let (code, _, err) = dev(d.path(), &d.path().join("dt"), &["run", "cargo", "test"]);
    assert_eq!(code, paddock_run::exit::USAGE, "{err}");
    assert!(err.contains("put `--` before the command") && err.contains("./dev run"), "{err}");
    for gone in ["heavy", "heavy-install", "throttle-install"] {
        let (code, _, err) = dev(d.path(), &d.path().join("dt"), &[gone, "--", "cargo", "test"]);
        assert_ne!(code, 0);
        assert!(
            err.contains(&format!("`./dev {gone}` is gone")) && err.contains("./dev run -- "),
            "{err}"
        );
    }
    assert!(!d.path().join("dt").try_exists().unwrap(), "nothing was started or kept");
}

/// Called as a tool, this program is that tool's front before it is anything of this repository's: it works outside a repository, without the
/// settings and folders of ./dev, and with a store that is not there.
#[cfg(unix)]
#[test]
fn called_by_the_name_of_a_tool_it_is_that_tool_and_nothing_else() {
    let d = tempfile::tempdir().unwrap();
    let (front, real) = (d.path().join("front"), d.path().join("real"));
    std::fs::create_dir_all(&front).unwrap();
    tool(&real, "cargo");
    std::os::unix::fs::symlink(crate::dev_bin::PATH, front.join("cargo")).unwrap();
    let mut called = paddock_testkit::TestCommand::new(front.join("cargo"));
    let store = d.path().join("no-store");
    let out = crate::dev_bin::harden(&mut called)
        .args(["run", "--json"])
        .current_dir(d.path())
        .env("PATH", format!("{}:{}:/usr/bin:/bin", front.display(), real.display()))
        .env("PADDOCK_DEV_HOME", &store)
        .env("DEVKIT_RUN_DIR", d.path().join("state"))
        .output()
        .unwrap();
    let (text, err) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert_eq!(out.status.code(), Some(3), "{text}{err}");
    assert!(text.starts_with("run --json held="), "{text}{err}");
    assert!(!store.try_exists().unwrap(), "nothing of ./dev was looked at");
}

/// The words of a source line that name this project: an app, the family, its server's program. The crates it is built from do not count.
fn names_in(text: &str, names: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.to_lowercase();
        let line = ["paddock_", "paddock-"].iter().fold(line, |l, start| {
            l.split(start)
                .skip(1)
                .fold(l.split(start).next().unwrap_or_default().to_string(), |mut out, rest| {
                    let crate_name = ["proc", "env", "run", "testkit", "workspace"].iter().any(|c| rest.starts_with(c));
                    out.push_str(if crate_name { "" } else { start });
                    out + rest
                })
        });
        found.extend(
            names
                .iter()
                .filter(|w| line.contains(w.as_str()))
                .map(|w| format!("{}: {w}", n + 1)),
        );
    }
    found
}

/// The crate is for any project: what one is called comes in through `program::Around`, never from its own text (decision 604).
#[test]
fn tree_the_crate_of_run_names_no_app_no_project_and_no_server() {
    let root = crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let folders = |p: PathBuf| {
        std::fs::read_dir(p)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
    };
    let mut names: Vec<String> = folders(root.join("apps")).filter(|n| !n.starts_with('.')).collect();
    names.extend(["paddock", "gitea"].map(String::from));
    assert!(names.len() > 5, "{names:?}");
    // The controls: a name is seen, and the crate's own is none.
    assert_eq!(
        names_in("x\nlet a = \"PADDOCK_DEV_TARGETS\"; // Pitcrew", &names),
        ["2: pitcrew", "2: paddock"]
    );
    assert!(names_in("use paddock_env::Os; // crates/paddock-run", &names).is_empty());
    let (mut read, mut found, mut todo) = (0, Vec::new(), vec![root.join("crates/paddock-run/src")]);
    while let Some(dir) = todo.pop() {
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            if paddock_testkit::path::is_dir(e.path()) {
                todo.push(e.path());
                continue;
            }
            read += 1;
            let text = std::fs::read_to_string(e.path()).unwrap();
            found.extend(names_in(&text, &names).into_iter().map(|f| format!("{}:{f}", e.path().display())));
        }
    }
    assert!(read > 30, "{read} files read");
    assert!(
        found.is_empty(),
        "say it through `program::Around`, or in general words: {found:#?}"
    );
}

/// Changed into text it would name another file, so no command of this tool takes it.
#[cfg(unix)]
#[test]
fn an_argument_that_is_no_text_is_refused() {
    use std::os::unix::ffi::OsStrExt;
    let d = tempfile::tempdir().unwrap();
    let out = crate::dev_bin::command()
        .args(["run", "--", "echo"])
        .arg(std::ffi::OsStr::from_bytes(b"x\xff"))
        .current_dir(d.path())
        .env("PADDOCK_DEV_TARGETS", d.path())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!((out.status.code(), out.stdout.as_slice()), (Some(64), &b""[..]), "{err}");
    assert!(err.contains("argument 4 is not valid text"), "{err}");
}

/// A push check of many rows names the variables that have no effect any more once, and where a person reads it. And each step finds the
/// settings in the home folder that its environment names.
#[cfg(unix)]
#[test]
fn old_variables_are_named_once_in_a_call() {
    const INNER: &str = "RUN_STEP_TEST_INNER";
    if let Ok(dir) = std::env::var(INNER) {
        let dir = Path::new(&dir);
        let env = paddock_env::vars().collect();
        let around = paddock_run::program::Around {
            state: Some(dir.join("state")),
            runs: Some(dir.join("logs")),
            ..Default::default()
        };
        for name in ["one", "two"] {
            let given = paddock_run::runner::Given::of(&paddock_run::safe::Argv::new(["true".to_string()]));
            let opts = paddock_run::runner::RunOpts::default();
            let job = paddock_run::program::Job {
                name,
                given,
                opts,
                row: None,
            };
            let over = paddock_dev::run_step::run(dir, &env, &around, job, &false.into());
            assert_eq!(over.end.exit, 0);
        }
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut own = paddock_testkit::TestCommand::new(std::env::current_exe().unwrap());
    let settings = own.home().join(if cfg!(target_os = "macos") {
        "Library/Application Support/devkit-run"
    } else {
        ".config/devkit-run"
    });
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::write(settings.join("config.toml"), "wait_max = often\n").unwrap();
    let out = own
        .args(["--exact", "--nocapture", "run::old_variables_are_named_once_in_a_call"])
        .env(INNER, dir.path())
        .env("THROTTLE_STALL", "7200")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    let warned = said.lines().filter(|l| l.starts_with("::warning::run: THROTTLE_STALL: no effect"));
    assert_eq!(warned.count(), 1, "{said}");
    assert_eq!(said.matches("wait_max = \"often\" is no number").count(), 2, "{said}");
}

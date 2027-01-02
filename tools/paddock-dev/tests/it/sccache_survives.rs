//! The compile cache's server outlives the step that uses it, with nobody choosing whom to spare: `./dev` starts it before the step
//! (`local_sccache::start_server`), so it stands in no group and no job of the step, and the step's end looks for nobody.
//!
//! The real sccache, on a port and with a folder of the test's own ([`Cache`]), never the machine's server. Each step ends by itself after
//! [`REST`] at the latest.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::sccache_eviction::Cache;
#[cfg(unix)]
use crate::sccache_eviction::PATIENCE;
use paddock_run::launch::{self, By, Step};
use paddock_run::programs::{Title, Work};
use paddock_testkit::StandIn;
use paddock_testkit::stand_in::{Actions, Exec, template_literal};
use paddock_testkit::wait::wait_until;
use paddock_testkit_start::recorded::{look_pid_file, read_pid_file};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long a step rests that somebody else ends. On Windows its end comes at once, and the rest only has to outlast a machine that stands still
/// (up to 54 s in run 15906). In a Linux container nobody ends the step of a killed launcher, so the test waits this long there.
const REST: Duration = if cfg!(windows) {
    paddock_testkit::MAX_SLEEP
} else {
    Duration::from_secs(45)
};

/// How a step ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    /// It fails.
    Fails,
    /// Its launcher is asked to stop, and passes that on.
    Stopped,
    /// Its launcher is killed.
    LauncherKilled,
}

const ALL: [How; 3] = [How::Fails, How::Stopped, How::LauncherKilled];

/// Runs a step that calls `sccache` with `args`, and ends it as `how` says once that call is done and `meanwhile` has looked. Nothing of the
/// step runs any more afterwards.
fn step(cache: &Cache, scratch: &Path, args: &[String], how: How, meanwhile: impl FnOnce()) {
    let dir = scratch.join(format!("{how:?}"));
    std::fs::create_dir_all(&dir).unwrap();
    let (pid, go) = (dir.join("pid"), dir.join("go"));
    let text = |p: &PathBuf| template_literal(&p.display().to_string());
    let args: Vec<String> = args.iter().map(|a| template_literal(a)).collect();
    let called = Actions::new()
        .runs(&Exec::program(&text(&cache.program())).without_call_arguments().args(args))
        .writes_atomically(&text(&pid), "{pid}\n");
    let program = StandIn::new(&dir, "build")
        .answers(match how {
            How::Fails => called.waits_for_file(&text(&go)).exit(1),
            How::Stopped | How::LauncherKilled => called.sleeps(REST),
        })
        .install()
        .unwrap();
    let program = program.program().display().to_string();
    if how == How::LauncherKilled {
        let mut run = cache.command(crate::dev_bin::PATH);
        let mut launcher = crate::dev_bin::harden(&mut run)
            .env("DEVKIT_RUN_DIR", dir.join("run"))
            .current_dir(&dir)
            .args(["run", "--no-wait", "--", &program])
            .spawn()
            .unwrap();
        let build = read_pid_file(&pid, "the step").expect_running("the step");
        meanwhile();
        launcher.kill().unwrap();
        launcher.wait().unwrap();
        wait_until("the step of a killed launcher has ended", || build.has_ended());
        return;
    }
    let (command, _folders) = cache.command(&program).into_parts();
    let mut meanwhile = Some(meanwhile);
    let mut stop = || {
        look_pid_file(&pid).ok()?;
        meanwhile.take()?();
        std::fs::write(&go, "").unwrap();
        (how == How::Stopped).then_some(15)
    };
    let step = Step::new(command, "build", Title::given(Some("build")), Work::Test);
    #[expect(clippy::disallowed_methods, reason = "the launcher's own end of a step is what is tested")]
    let ended = launch::run(step, None, &mut stop).unwrap_or_else(|_| panic!("the step did not start"));
    assert!(meanwhile.is_none(), "{how:?}: the step's call to sccache was not seen: {ended:?}");
    let by = if how == How::Stopped { By::Stop(15) } else { By::Itself };
    assert_eq!(ended.by, by);
    assert!(!ended.status.is_some_and(|s| s.success()), "{how:?}: {ended:?}");
}

#[test]
fn a_server_started_before_a_step_answers_after_its_end() {
    // Short names: sccache makes a socket below its work folder.
    let scratch = tempfile::tempdir().unwrap();
    let scratch = scratch.path();
    let cache = Cache::start(&scratch.join("cache"), &scratch.join("work"));
    let compile = cache.one_crate();
    for (before, how) in (0..).zip(ALL) {
        // The count is the server's own since its start: another server on the port would begin at none.
        step(&cache, scratch, &compile, how, || {
            assert_eq!(
                cache.asked(),
                Some(before + 1),
                "{how:?}: the step's compile went through the server"
            );
        });
        assert_eq!(cache.asked(), Some(before + 1), "{how:?}: the same server answers");
    }
    // Positive control: the question sees a server that is gone.
    cache.stop();
    wait_until("nobody answers for a stopped server", || cache.asked().is_none());
}

/// Why the order counts: on Windows a server that a step starts is in the step's job and ends with it. (On Unix it leaves by itself.)
#[cfg(windows)]
#[test]
fn control_a_server_started_inside_a_step_ends_with_it() {
    // Short names: sccache makes a socket below its work folder.
    let scratch = tempfile::tempdir().unwrap();
    let scratch = scratch.path();
    let cache = Cache::start(&scratch.join("cache"), &scratch.join("work"));
    for how in ALL {
        // The port is known to be usable; the step's own server takes it.
        cache.stop();
        wait_until("the port is free", || cache.asked().is_none());
        step(&cache, scratch, &["--start-server".into()], how, || {
            assert_eq!(cache.asked(), Some(0), "{how:?}: the step's server answers while the step runs");
        });
        wait_until("the step's server ended with the step", || cache.asked().is_none());
    }
}

/// The real tool in a home of its own, with a server on the port of `cache`, whose program is the real sccache.
#[cfg(unix)]
struct Tool<'a> {
    cache: &'a Cache,
    home: PathBuf,
    /// `<home>/tools/sccache/<version>`.
    installed: PathBuf,
}

#[cfg(unix)]
impl<'a> Tool<'a> {
    fn install(cache: &'a Cache, home: PathBuf) -> Tool<'a> {
        let version = paddock_dev::ci_setup_rust::SCCACHE_VERSION;
        let installed = home.join("tools").join("sccache").join(version);
        std::fs::create_dir_all(&installed).unwrap();
        // Our server never ends by itself: this one does, soon, when its test is killed. The tool takes a server for its own by the path
        // of its program, `<home>/tools/sccache/<version>/sccache` and what follows after a space.
        let real = installed.join("sccache itself").join("sccache");
        std::fs::create_dir_all(real.parent().unwrap()).unwrap();
        std::fs::copy(cache.program(), &real).unwrap();
        // The tool names no configuration file, so its start would wait only sccache's own ten seconds.
        let (real, conf, idle) = (real.display(), cache.conf(), PATIENCE.as_secs());
        let text = format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && exec echo 'sccache {version}'\nSCCACHE_CONF='{}' SCCACHE_IDLE_TIMEOUT={idle} exec '{real}' \"$@\"\n",
            conf.display()
        );
        paddock_testkit::exe::write_program(installed.join("sccache"), text).unwrap();
        let tool = Tool { cache, home, installed };
        tool.lose_the_server();
        tool
    }

    fn command(&self, program: &str) -> paddock_testkit::TestCommand {
        let mut c = self.cache.command(program);
        c.env("PADDOCK_DEV_HOME", &self.home).env("PADDOCK_SCCACHE_BACKEND", "local");
        c.env_remove("CI").env_remove("GITHUB_ACTIONS").env_remove("RUSTC_WRAPPER");
        c
    }

    fn lose_the_server(&self) {
        self.cache.stop();
        wait_until("nobody answers for a stopped server", || self.cache.asked().is_none());
    }

    /// Compiles through the server, as a build does.
    fn compile(&self, compile: &[String]) {
        let out = self.cache.command("sccache").args(compile).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    /// `./dev sccache restart` in `folder`; what it said.
    fn restart(&self, folder: &Path) -> String {
        let out = self
            .command(crate::dev_bin::PATH)
            .current_dir(folder)
            .args(["sccache", "restart"])
            .output()
            .unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "{said}");
        said
    }

    /// What `./dev sccache env` in `folder` exports; the wrapper is among it.
    fn sccache_env(&self, folder: &Path) -> Vec<(String, String)> {
        let out = self
            .command(crate::dev_bin::PATH)
            .current_dir(folder)
            .args(["sccache", "env"])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        let vars: Vec<(String, String)> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| l.strip_prefix("export ")?.split_once('='))
            .map(|(k, v)| (k.into(), v.trim_matches('\'').into()))
            .collect();
        assert!(vars.iter().any(|(k, _)| k == "RUSTC_WRAPPER"), "no wrapper: {said}");
        vars
    }
}

/// What every worktree of a machine uses, in the state in which main's tool of 24 December 2026 left it: one place for its wrapper and its
/// starter, and two shared files that name them.
#[cfg(unix)]
struct Shared {
    /// The main checkout and a linked worktree of it.
    main: PathBuf,
    branch: PathBuf,
    wrapper: PathBuf,
    /// Names the wrapper.
    config: PathBuf,
    /// Names the starter.
    launcher: PathBuf,
    files: [PathBuf; 4],
}

#[cfg(unix)]
impl Shared {
    fn make(tool: &Tool<'_>, scratch: &Path) -> Shared {
        let (main, branch, root) = (scratch.join("repository"), scratch.join("branch"), scratch.join("worktrees"));
        std::fs::create_dir_all(&main).unwrap();
        let worktree_root = root.display().to_string();
        for args in [
            &["init", "-q"][..],
            &["config", "paddock.worktreeRoot", &worktree_root],
            &["config", "user.name", "test"],
            &["config", "user.email", "test@example.invalid"],
            &["commit", "-q", "--allow-empty", "-m", "first"],
            &["worktree", "add", "-q", &branch.display().to_string()],
        ] {
            let out = tool.command("git").current_dir(&main).args(args).output().unwrap();
            assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        }
        let (wrapper, launch) = (tool.installed.join("shim").join("sccache"), tool.installed.join("launch"));
        let (launcher, config) = (
            tool.home.join("sccache-run").join("launcher"),
            root.join(".cargo").join("config.toml"),
        );
        let mark = "# Written by `./dev sccache env` (local_sccache::ensure_machine_config); remove the file to stop.";
        for (file, text) in [
            (&wrapper, "#!/bin/bash\n# paddock-sccache-shim-format: 3\n".to_string()),
            (&launch, "#!/bin/sh\n".to_string()),
            (&launcher, launch.display().to_string()),
            (
                &config,
                format!("{mark}\n[build]\nrustc-wrapper = {:?}\n", wrapper.display().to_string()),
            ),
        ] {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        Shared {
            files: [wrapper.clone(), launch, launcher.clone(), config.clone()],
            main,
            branch,
            wrapper,
            config,
            launcher,
        }
    }

    /// The text of each shared file and when it was written.
    fn state(&self) -> [(String, std::time::SystemTime); 4] {
        self.files.each_ref().map(|f| {
            (
                std::fs::read_to_string(f).unwrap(),
                std::fs::metadata(f).unwrap().modified().unwrap(),
            )
        })
    }
}

/// A branch with another wrapper than main's changes nothing that the other worktrees use. `./dev worktree add` runs the same command.
#[cfg(unix)]
#[test]
fn sccache_env_of_a_branch_leaves_the_wrapper_of_the_others_and_their_configuration_alone() {
    // Short names: sccache makes a socket below its work folder.
    let scratch = tempfile::tempdir().unwrap();
    let scratch = scratch.path();
    let cache = Cache::start(&scratch.join("cache"), &scratch.join("work"));
    let tool = Tool::install(&cache, scratch.join("home"));
    let shared = Shared::make(&tool, scratch);
    let before = shared.state();
    let vars = tool.sccache_env(&shared.branch);
    assert_eq!(shared.state(), before);
    let own = &vars.iter().find(|(k, _)| k == "RUSTC_WRAPPER").unwrap().1;
    assert!(
        paddock_testkit::path::is_file(Path::new(own)) && *own != shared.wrapper.display().to_string(),
        "{own}"
    );

    // Positive control: the same command does write the configuration when the wrapper it names is gone.
    std::fs::remove_file(&shared.wrapper).unwrap();
    tool.sccache_env(&shared.branch);
    assert!(std::fs::read_to_string(&shared.config).unwrap().contains(own));
}

/// `./dev sccache restart` in a branch's worktree gives a new server and leaves what every worktree uses, with a server up and with none.
/// The positive control is the same command in the main checkout: it moves both files.
#[cfg(unix)]
#[test]
fn a_restart_in_a_branch_moves_the_server_and_nothing_that_the_other_worktrees_use() {
    // Short names: sccache makes a socket below its work folder.
    let scratch = tempfile::tempdir().unwrap();
    let scratch = scratch.path();
    let cache = Cache::start(&scratch.join("cache"), &scratch.join("work"));
    let tool = Tool::install(&cache, scratch.join("home"));
    let shared = Shared::make(&tool, scratch);
    let before = shared.state();
    // None is up yet; the second one replaces the server of the first.
    for up in [false, true] {
        assert_eq!(cache.asked().is_some(), up);
        if up {
            // The count is the server's own since its start: a new one begins at none.
            tool.compile(&cache.one_crate());
            assert_eq!(cache.asked(), Some(1));
        }
        let said = tool.restart(&shared.branch);
        assert_eq!(cache.asked(), Some(0), "a server up before: {up}; {said}");
        assert_eq!(shared.state(), before, "a server up before: {up}; {said}");
        assert!(said.contains("only a restart in the main checkout moves it"), "{said}");
    }
    tool.restart(&shared.main);
    for (file, old) in [(&shared.config, &before[3].0), (&shared.launcher, &before[2].0)] {
        assert_ne!(&std::fs::read_to_string(file).unwrap(), old, "{}", file.display());
    }
}

/// A server that is lost in the middle of a step comes back with the next compile, a C compile of a build script too: cargo gives a build
/// script `RUSTC_WRAPPER`, a gate's row has it as well, and it names our own wrapper. The launcher is the real tool.
#[cfg(unix)]
#[test]
fn a_lost_server_comes_back_with_the_next_compile_of_a_step_that_names_our_wrapper() {
    // Short names: sccache makes a socket below its work folder.
    let scratch = tempfile::tempdir().unwrap();
    let scratch = scratch.path();
    let cache = Cache::start(&scratch.join("cache"), &scratch.join("work"));
    let tool = Tool::install(&cache, scratch.join("home"));
    let vars = tool.sccache_env(scratch);
    let wrapper = &vars.iter().find(|(k, _)| k == "RUSTC_WRAPPER").unwrap().1;

    let (source, object) = (scratch.join("x.c"), scratch.join("x.o"));
    std::fs::write(&source, "int f(void) { return 1; }\n").unwrap();
    let c_compile = ["cc", "-c", &source.display().to_string(), "-o", &object.display().to_string()].map(String::from);
    for compile in [c_compile.to_vec(), cache.one_crate()] {
        tool.lose_the_server();
        let step = vars.iter().map(|(k, v)| (k.as_str(), v.as_str()));
        let out = tool.command(wrapper).envs(step).args(&compile).output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{compile:?}: {said}");
        assert_eq!(cache.asked(), Some(1), "{compile:?}: {said}");
    }
}

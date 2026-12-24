//! The compile cache's server outlives the step that uses it, with nobody choosing whom to spare: `./dev` starts it before the step
//! (`local_sccache::start_server`), so it stands in no group and no job of the step, and the step's end looks for nobody.
//!
//! The real sccache, on a port and with a folder of the test's own ([`Cache`]), never the machine's server. Each step ends by itself after
//! [`REST`] at the latest.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::sccache_eviction::Cache;
use paddock_run::launch::{self, By, Step};
use paddock_run::programs::{Title, Work};
use paddock_testkit::StandIn;
use paddock_testkit::stand_in::{Actions, Exec, template_literal};
use paddock_testkit::wait::wait_until;
use paddock_testkit_start::recorded::{look_pid_file, read_pid_file};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long a step rests that somebody else ends.
const REST: Duration = Duration::from_secs(45);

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

/// A server that is lost in the middle of a step comes back with the next compile, a C compile of a build script too: cargo gives a build
/// script `RUSTC_WRAPPER`, a gate's row has it as well, and it names our own wrapper. The launcher is the real tool.
#[cfg(unix)]
#[test]
fn a_lost_server_comes_back_with_the_next_compile_of_a_step_that_names_our_wrapper() {
    // Short names: sccache makes a socket below its work folder.
    let scratch = tempfile::tempdir().unwrap();
    let scratch = scratch.path();
    let cache = Cache::start(&scratch.join("cache"), &scratch.join("work"));
    let home = scratch.join("home");
    // The program the tool installs: the real one, whose server ends by itself soon when this test is killed.
    let installed = home.join("tools").join("sccache").join(paddock_dev::ci_setup_rust::SCCACHE_VERSION);
    std::fs::create_dir_all(&installed).unwrap();
    let version = format!("sccache {}", paddock_dev::ci_setup_rust::SCCACHE_VERSION);
    let real = cache.program().display().to_string();
    let text = format!("#!/bin/sh\n[ \"$1\" = --version ] && exec echo '{version}'\nSCCACHE_IDLE_TIMEOUT=60 exec '{real}' \"$@\"\n");
    paddock_testkit::exe::write_program(&installed.join("sccache"), text.as_bytes()).unwrap();
    let command = |program: &str| {
        let mut c = cache.command(program);
        c.env("PADDOCK_DEV_HOME", &home).env("PADDOCK_SCCACHE_BACKEND", "local");
        c.env_remove("CI").env_remove("GITHUB_ACTIONS").env_remove("RUSTC_WRAPPER");
        c
    };
    let lose_the_server = || {
        cache.stop();
        wait_until("nobody answers for a stopped server", || cache.asked().is_none());
    };
    lose_the_server();
    let out = command(crate::dev_bin::PATH).args(["sccache", "env"]).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    let exports = String::from_utf8(out.stdout).unwrap();
    let vars: Vec<(&str, &str)> = exports
        .lines()
        .filter_map(|l| l.strip_prefix("export ")?.split_once('='))
        .map(|(k, v)| (k, v.trim_matches('\'')))
        .collect();
    let wrapper = vars
        .iter()
        .find(|(k, _)| *k == "RUSTC_WRAPPER")
        .unwrap_or_else(|| panic!("no wrapper: {said}"))
        .1;

    let source = scratch.join("x.c");
    std::fs::write(&source, "int f(void) { return 1; }\n").unwrap();
    let c_compile = [
        "cc",
        "-c",
        &source.display().to_string(),
        "-o",
        &scratch.join("x.o").display().to_string(),
    ]
    .map(String::from);
    for compile in [c_compile.to_vec(), cache.one_crate()] {
        lose_the_server();
        let out = command(wrapper).envs(vars.iter().copied()).args(&compile).output().unwrap();
        assert!(out.status.success(), "{compile:?}: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(cache.asked(), Some(1), "{compile:?}: {}", String::from_utf8_lossy(&out.stderr));
    }
}

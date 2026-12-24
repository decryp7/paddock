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
        .runs(&Exec::program("sccache").without_call_arguments().args(args))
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

/// Temporary, reverted with the next commit: which programs run while Spotter's `aws-lc-sys` builds on Windows, and is `mspdbsrv` among them?
#[cfg(windows)]
#[test]
fn build_look_for_mspdbsrv() {
    use paddock_testkit::TestCommand;
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    paddock_testkit::build_cost::charge("cargo build of aws-lc-sys and of a crate with /Zi");
    const WATCHED: [&str; 8] = [
        "mspdbsrv.exe",
        "cl.exe",
        "link.exe",
        "rust-lld.exe",
        "nasm.exe",
        "ml64.exe",
        "cmake.exe",
        "msbuild.exe",
    ];
    fn during(what: impl FnOnce()) -> BTreeMap<String, u32> {
        let done = AtomicBool::new(false);
        std::thread::scope(|s| {
            let looker = s.spawn(|| {
                let mut seen = BTreeMap::new();
                loop {
                    // One more look after the end: mspdbsrv stays for a while.
                    let last = done.load(Ordering::Relaxed);
                    let out = TestCommand::new("tasklist").args(["/NH", "/FO", "CSV"]).output().unwrap();
                    let list = String::from_utf8_lossy(&out.stdout).to_lowercase();
                    *seen.entry("looks".to_string()).or_insert(0) += 1;
                    for name in WATCHED.iter().filter(|n| list.contains(&format!("\"{n}\""))) {
                        *seen.entry((*name).to_string()).or_insert(0) += 1;
                    }
                    if last {
                        break;
                    }
                }
                seen
            });
            what();
            done.store(true, Ordering::Relaxed);
            looker.join().unwrap()
        })
    }
    let scratch = tempfile::tempdir().unwrap();
    let cargo = |dir: &Path, args: &[&str]| {
        let mut c = TestCommand::new("cargo");
        // The compiler is looked up as in the job, and runs here, not in the shared server.
        c.envs(paddock_env::vars())
            .env("RUSTC_WRAPPER", "")
            .env("CARGO_TARGET_DIR", scratch.path().join("t"))
            .current_dir(dir)
            .args(args);
        let out = c.output().unwrap();
        println!("cargo {args:?}: {}\n{}", out.status, String::from_utf8_lossy(&out.stderr));
        out.status.success()
    };
    let before = during(|| ());
    println!("LOOK before: {before:?}");
    let spotter = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        // No path of the app in one piece: the planner would take this file for a reader of the app.
        .join(["apps", "spotter"].join("/"));
    let mut built = false;
    let aws = during(|| built = cargo(&spotter, &["build", "--locked", "-p", "aws-lc-sys"]));
    println!("LOOK aws-lc-sys built={built}: {aws:?}");
    // Control: the look sees mspdbsrv where a compile writes its debug information through it.
    let own = scratch.path().join("own");
    std::fs::create_dir_all(own.join("src")).unwrap();
    std::fs::write(
        own.join("Cargo.toml"),
        "[package]\nname = \"own\"\nversion = \"0.0.0\"\nedition = \"2021\"\n[build-dependencies]\ncc = \"1\"\n[workspace]\n",
    )
    .unwrap();
    std::fs::write(own.join("src/lib.rs"), "").unwrap();
    std::fs::write(own.join("a.c"), "int a(void) { return 1; }\n").unwrap();
    let build = "fn main() { let o = std::env::var(\"OUT_DIR\").unwrap(); cc::Build::new().file(\"a.c\").flag(\"/Zi\").flag(\"/FS\")\
                 .flag(format!(\"/Fd{o}\\\\a.pdb\")).compile(\"a\"); }\n";
    std::fs::write(own.join("build.rs"), build).unwrap();
    let mut built_own = false;
    let control = during(|| {
        built_own = cargo(&own, &["build"]);
    });
    println!("LOOK control /Zi built={built_own}: {control:?}");
    assert!(built && built_own, "the look failed: a build failed");
    assert!(
        aws.contains_key("cl.exe"),
        "the look failed: no compile of aws-lc-sys was seen: {aws:?}"
    );
    assert!(
        control.contains_key("mspdbsrv.exe"),
        "the look failed: the look sees no mspdbsrv where one must run: {control:?}"
    );
}

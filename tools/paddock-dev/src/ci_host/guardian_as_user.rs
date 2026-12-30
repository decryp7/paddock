//! `dev ci guardian-as-user`: runs the orphan guardian's acting tests as a non-root user
//! (ADR 0076 amendment 2026-11-09; docs/plans/ci-in-rust.md, WP-5). The Linux CI containers run as
//! root, and the guardian is off for root, so the crates job alone never runs the guardian's Linux code (`exe_of` through `/proc`,
//! `owner_holds_pipe`) in acting mode: as root those tests assert the root behaviour instead.
//!
//! Run from `crates/`: archives the tests of `paddock-proc`, `paddock-chromium` and `paddock-run` (`cargo nextest archive`, all features), then
//! runs the guardian tests, `paddock-chromium`'s owner-killed test and `paddock-run`'s killed test from the archive with `cargo nextest run --profile ci` as
//! `PADDOCK_TEST_UID` (default 65534, nobody) through `setpriv`, with a private `TMPDIR` and `HOME`. As root it drops to that user; run
//! by a user it runs the tests directly. nextest runs each test in a process of its own, because the tests share no guardian: the
//! guardian is one per process, and a test that ends it (or kills an owner) must not take other tests' keepers with it (CI run 9011;
//! the sharing of one libtest process broke these tests three times). Each failure prints one `::error::` line with the command, its
//! exit code and the next step (ER-27); the job summary says what ran. The tests that could not look are named when the tests have ended,
//! failed or not. A stop from outside, such as a cancelled job, ends this step at once: then nobody reads which tests could not look.
//!
//! Everything that starts a program, asks who runs it or changes an owner sits behind [`Machine`], so the root path (which a test cannot
//! take: it would need `sudo`) is tested with a fake that records the command lines. Both programs compile or test as long as
//! something of them moves ([`ToolCall::builds`]).

use super::Step;
use crate::child_env::{Ask, Tell};
use crate::ci_tool::{Output, Ran, ToolCall};
use clap::Args as ClapArgs;
use paddock_ci_config::settings::{PADDOCK_BROWSER_NO_SANDBOX, PADDOCK_STAND_IN_BIN, PADDOCK_TEST_UID};
use paddock_env::not_measured;
use paddock_run::programs::Work;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// `dev ci guardian-as-user` (no arguments: `PADDOCK_TEST_UID` and the job's summary file come from the environment).
#[derive(ClapArgs, Debug)]
pub struct GuardianAsUserArgs {}

/// The short name the CLI uses.
pub type Args = GuardianAsUserArgs;

const NAME: &str = "guardian-as-user";

/// What the step needs from the machine.
pub trait Machine {
    /// The effective user id of this process.
    fn euid(&self) -> Result<u32, String>;
    /// Whether `program` is on `PATH`.
    fn has_program(&self, program: &str) -> bool;
    /// Runs a program (its `run:` and `ran:` lines go to `log`).
    fn run(&self, call: &ToolCall, log: &mut dyn Write) -> Result<Ran, String>;
    /// Gives a file or folder to a user and group id; a link itself, never what it points to.
    fn chown(&self, path: &Path, uid: u32) -> Result<(), String>;
}

/// The machine this process runs on.
pub struct Real<'a> {
    /// The job's environment.
    pub env: &'a HashMap<String, String>,
}

impl Machine for Real<'_> {
    fn euid(&self) -> Result<u32, String> {
        let ran = ToolCall::new("id").args(["-u"]).run(self.env, &mut std::io::sink());
        // How a failed `id -u` ended (exit or signal, its last words), not only what it printed (ER-27).
        if let Some(why) = crate::ci_tool::probe_failure("id -u", &ran) {
            return Err(why);
        }
        let ran = ran?;
        let said = ran.stdout?;
        said.trim().parse().map_err(|_| format!("`id -u` said '{}'", said.trim()))
    }

    fn has_program(&self, program: &str) -> bool {
        crate::pathfind::on_path(self.env, program)
    }

    fn run(&self, call: &ToolCall, log: &mut dyn Write) -> Result<Ran, String> {
        call.run(self.env, log)
    }

    fn chown(&self, path: &Path, uid: u32) -> Result<(), String> {
        #[cfg(unix)]
        {
            std::os::unix::fs::lchown(path, Some(uid), Some(uid)).map_err(|e| e.to_string())
        }
        #[cfg(not(unix))]
        {
            let _ = (path, uid);
            Err("changing an owner is not done on this OS".to_string())
        }
    }
}

/// What the build and the tests may see besides the base list: the gates' list (`child_env::PASS`: the toolchain, the compile cache,
/// the temp folder), without its `PADDOCK_*` (the job's `PADDOCK_DEV_TOKEN` matches it, and no program here needs it), plus what this step
/// reads: the image's `DUCKDB_*` and `CHROMIUM_TEST_PATH` (the owner-killed test starts a real browser), the sandbox opt-in of the job
/// (the container runs as root) and the settings of the step itself, `RUSTDOCFLAGS` and `RUSTC_WORKSPACE_WRAPPER` as cargo's cache key
/// reads them.
pub fn child_pass() -> Vec<&'static str> {
    const EXTRA: &[&str] = &[
        "DUCKDB_*",
        "CHROMIUM_TEST_PATH",
        "RUSTDOCFLAGS",
        "RUSTC_WORKSPACE_WRAPPER",
        PADDOCK_BROWSER_NO_SANDBOX.name,
        PADDOCK_TEST_UID.name,
        "PADDOCK_PROC_*",
        "PADDOCK_CI_*",
        // A built stand-in the job names (ER-47: the tests keep it); otherwise the step builds one, see `run_with`.
        PADDOCK_STAND_IN_BIN.name,
    ];
    crate::child_env::PASS
        .iter()
        .copied()
        .filter(|n| *n != "PADDOCK_*")
        .chain(EXTRA.iter().copied())
        .collect()
}

/// The nextest filterset of what the step runs: the guardian tests of `paddock-proc`, `paddock-chromium`'s owner-killed browser test and
/// `paddock-run`'s killed test.
pub const FILTERSET: &str = "(package(paddock-proc) & test(guardian::)) | (package(paddock-chromium) & test(launch::tests::a_browser_whose_owner_is_killed)) \
    | (package(paddock-run) & test(leak::a_killed_test))";

/// The name of that selection in the summary and in errors.
const TESTS: &str = "guardian::";

/// The test kit's stand-in program and the variable that names a built one (`paddock_testkit::stand_in::{STAND_IN_BIN,
/// STAND_IN_ENV}`; the kit is only a dev-dependency here, so a test holds these equal to the kit's).
pub const STAND_IN_BIN: &str = "paddock-stand-in";
/// See [`STAND_IN_BIN`].
pub const STAND_IN_ENV: &str = PADDOCK_STAND_IN_BIN.name;

/// The stand-in's path in the output of `cargo build --message-format=json`: the `executable` of the `compiler-artifact` line whose
/// target is [`STAND_IN_BIN`].
pub fn stand_in_of(build_output: &str) -> Option<String> {
    build_output.lines().find_map(|l| {
        // conformance: dropped-error — cargo writes other lines between its JSON; a build in which none names the program is said by the caller
        let v: serde_json::Value = serde_json::from_str(l.trim()).ok()?;
        (v["reason"] == "compiler-artifact" && v["target"]["name"] == STAND_IN_BIN)
            .then(|| v["executable"].as_str().map(str::to_string))
            .flatten()
    })
}

/// A private folder (mode 0700) under the temp folder that is removed at the end.
struct Private(PathBuf);

impl Private {
    fn make(base: &Path) -> std::io::Result<Private> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dir = base.join(format!("guardian-as-user.{}.{nanos}", std::process::id()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
        }
        #[cfg(not(unix))]
        std::fs::create_dir_all(&dir)?;
        Ok(Private(dir))
    }
}

impl Drop for Private {
    fn drop(&mut self) {
        if let Err(e) = crate::safe_remove::delete_folder(&self.0) {
            eprintln!("::warning::{NAME}: the folder {} stays: {e}. Remove it by hand.", self.0.display());
        }
    }
}

/// Gives `root` and every folder in it back to root, from the outside in: the tests ran as somebody else, and root reads and deletes
/// what is theirs only with a right that a job can lack. Each folder is ours before the walk
/// enters it; only a program of the tests that still runs inside one that all may write to could change it under the walk.
fn take_back(machine: &dyn Machine, root: &Path) -> Result<(), String> {
    let mut open = vec![root.to_path_buf()];
    while let Some(dir) = open.pop() {
        let said = |e: String| format!("{}: {e}", dir.display());
        machine.chown(&dir, 0).map_err(said)?;
        for entry in std::fs::read_dir(&dir).map_err(|e| said(e.to_string()))? {
            let entry = entry.map_err(|e| said(e.to_string()))?;
            // The kind of the entry itself: a link to a folder is no folder here.
            if entry.file_type().map_err(|e| said(e.to_string()))?.is_dir() {
                open.push(entry.path());
            }
        }
    }
    Ok(())
}

/// The command over the real machine.
pub fn run(env: &HashMap<String, String>, ask: Ask<'_>, out: &mut dyn Write) -> i32 {
    run_with(&Real { env }, env, ask, out)
}

/// The command over a machine (tests).
pub fn run_with(machine: &dyn Machine, env: &HashMap<String, String>, ask: Ask<'_>, out: &mut dyn Write) -> i32 {
    let mut step = Step {
        env,
        out,
        windows: false,
        name: NAME,
    };
    let mut uid: u32 = match step.var(PADDOCK_TEST_UID.name).map(str::parse) {
        None => 65534,
        Some(Ok(u)) => u,
        Some(Err(why)) => {
            return step.fail(
                format!(
                    "PADDOCK_TEST_UID is '{}', not a user id ({why}).",
                    step.var(PADDOCK_TEST_UID.name).unwrap_or("")
                ),
                "set it to a number, or leave it unset (65534, nobody).",
            );
        }
    };
    let summary = PathBuf::from(step.var("GITHUB_STEP_SUMMARY").unwrap_or("/dev/null"));
    let euid = match machine.euid() {
        Ok(u) => u,
        Err(e) => {
            return step.fail(
                format!("cannot tell who runs this step: {e}."),
                "check that `id` is installed in the image.",
            );
        }
    };
    let as_user: Vec<String> = if euid == 0 {
        if !machine.has_program("setpriv") {
            return step.fail(
                format!("setpriv (util-linux) is missing, so the tests cannot run as uid {uid}."),
                "install util-linux in the image.",
            );
        }
        [
            "setpriv".to_string(),
            format!("--reuid={uid}"),
            format!("--regid={uid}"),
            "--clear-groups".into(),
            "--no-new-privs".into(),
            "--".into(),
        ]
        .to_vec()
    } else {
        uid = euid;
        Vec::new()
    };

    step.say("Archiving the tests of paddock-proc, paddock-chromium and paddock-run");
    let Some(temp) = super::temp_folder(env) else {
        return step.fail(
            "no temp folder (TMPDIR, RUNNER_TEMP, TEMP or TMP) is set.",
            "run this step in a runner job.",
        );
    };
    let private = match Private::make(&temp) {
        Ok(p) => p,
        Err(e) => {
            return step.fail(
                format!("cannot make a private folder under {}: {e}.", temp.display()),
                "make the temp folder writable.",
            );
        }
    };
    let build_log = private.0.join("build.log");
    let archive = private.0.join("guardian.tar.zst");
    let run_dir = private.0.join("run");
    // The build log lives in the private folder of the user's tests too, so the private folder is made first and handed over after.
    let mut log = Vec::new();
    let build = ToolCall::new("cargo")
        .args([
            "nextest",
            "archive",
            "--all-features",
            "-p",
            "paddock-proc",
            "-p",
            "paddock-chromium",
            "-p",
            "paddock-run",
            "--archive-file",
        ])
        .args([archive.display().to_string()])
        .pass(child_pass())
        .builds()
        .output(Output::File(build_log.clone()));
    let ran = machine.run(&build, &mut log);
    flush(&mut step, &mut log);
    let ran = match ran {
        Ok(r) => r,
        Err(e) => {
            return step.fail(
                format!("cargo could not be started: {e}"),
                "check that cargo is on PATH in the image.",
            );
        }
    };
    if !ran.success {
        // The shell's output, line for line (it stays the reference until WP-11 deletes it): the last lines of the build log
        // unindented (`tail -n 40`), then its one error line, whose next step is the sentence after the semicolon.
        let lines: Vec<&str> = ran.stderr.lines().collect();
        for l in &lines[lines.len().saturating_sub(crate::ci_tool::TAIL_LINES)..] {
            step.say(l);
        }
        step.say("::error::guardian-as-user: cargo nextest archive failed (output above); fix the build first");
        return 1;
    }
    // The tests' fake programs are the test kit's stand-in. Unnamed, the kit compiles it into the build folder of the test program,
    // which the user the tests drop to cannot write (ci.yml 8359: "cannot make a build folder in /target/debug: Permission denied").
    // So it is built here, before the drop, and named to the tests; a stand-in the job names is used as it is.
    let stand_in = match step.var(STAND_IN_ENV).filter(|v| !v.is_empty()) {
        Some(named) => named.to_string(),
        None => {
            let stand_in_log = private.0.join("stand-in.log");
            let build = ToolCall::new("cargo")
                .args(["build", "-p", "paddock-testkit", "--bin", STAND_IN_BIN, "--message-format=json"])
                .pass(child_pass())
                .builds()
                .output(Output::File(stand_in_log.clone()));
            let mut log = Vec::new();
            let ran = machine.run(&build, &mut log);
            flush(&mut step, &mut log);
            match ran {
                Ok(r) if r.success => match stand_in_of(&r.stderr) {
                    Some(p) => p,
                    None => {
                        // When cargo's output can't be read, that stands in its place.
                        let last = r.stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("nothing");
                        return step.fail(
                            format!("cargo built no {STAND_IN_BIN}; its output ends with: {last}."),
                            "check that paddock-testkit still has its paddock-stand-in binary.",
                        );
                    }
                },
                Ok(r) => {
                    return step.fail(
                        format!("cargo build of {STAND_IN_BIN} failed ({}); see {}.", r.how, stand_in_log.display()),
                        "fix the build first.",
                    );
                }
                Err(e) => {
                    return step.fail(
                        format!("cargo could not be started: {e}"),
                        "check that cargo is on PATH in the image.",
                    );
                }
            }
        }
    };

    if let Err(e) = std::fs::create_dir(&run_dir) {
        return step.fail(format!("cannot make {}: {e}.", run_dir.display()), "make the temp folder writable.");
    }
    let store_config = private.0.join("store.toml");
    if let Err(e) = std::fs::write(&store_config, format!("[store]\ndir = '{}'\n", run_dir.join("store").display())) {
        return step.fail(
            format!("cannot write {}: {e}.", store_config.display()),
            "make the temp folder writable.",
        );
    }
    let cwd = match std::env::current_dir() {
        Ok(d) => d,
        Err(e) => return step.fail(format!("cannot read the working folder: {e}."), "run this step from crates/."),
    };
    // The tests that could not look are named as in every other step. The file lies in the private folder, where the user of the tests can write
    // it once it is his: a test that cannot write it fails.
    let within = |name: &str| (name == "RUNNER_TEMP").then(|| private.0.display().to_string());
    ask(Work::Test, &within, &mut |tell| {
        let said = told(tell);
        if euid == 0 {
            // The inner one first: once the outer one is somebody else's, root reaches into it only with a right that a job can lack.
            for dir in said.iter().chain([&run_dir, &private.0]) {
                if let Err(e) = machine.chown(dir, uid) {
                    return step.fail(
                        format!("cannot give {} to uid {uid}: {e}.", dir.display()),
                        "check the image's users.",
                    );
                }
            }
        }
        let guardian_log = private.0.join("guardian.log");
        let mut text = String::from("### Orphan guardian as a user\n\n| Tests | As | Result | Time |\n|---|---|---|---|\n");
        let mut argv = as_user.clone();
        argv.extend([
            "env".to_string(),
            format!("TMPDIR={}", private.0.display()),
            format!("HOME={}", private.0.display()),
            format!("PADDOCK_PROC_GUARDIAN_LOG={}", guardian_log.display()),
            format!("{STAND_IN_ENV}={stand_in}"),
        ]);
        argv.extend(said.iter().map(|file| format!("{}={}", not_measured::VAR, file.display())));
        argv.extend([
            "cargo".to_string(),
            "nextest".to_string(),
            "run".to_string(),
            "--archive-file".to_string(),
            archive.display().to_string(),
            "--extract-to".to_string(),
            run_dir.display().to_string(),
            "--workspace-remap".to_string(),
            cwd.display().to_string(),
            // The ci profile writes its JUnit report into nextest's store folder, the workspace's own target folder unless a config names
            // another (root's, or read-only, so not the user's): a tool config puts it in the user's own folder.
            "--tool-config-file".to_string(),
            format!("guardian:{}", store_config.display()),
            "--profile".to_string(),
            "ci".to_string(),
            "--no-tests=fail".to_string(),
            "-E".to_string(),
            FILTERSET.to_string(),
        ]);
        step.say(format!("Running as uid {uid}: {}", argv.join(" ")));
        let started = Instant::now();
        let call = ToolCall::new(argv[0].clone())
            .args(argv[1..].iter().cloned())
            .pass(child_pass())
            .builds()
            .output(Output::Stream);
        let mut log = Vec::new();
        let ran = machine.run(&call, &mut log);
        flush(&mut step, &mut log);
        let took = started.elapsed().as_secs();
        if euid == 0
            && let Err(e) = take_back(machine, &private.0)
        {
            step.say(format!("::warning::{NAME}: cannot take the tests' folder back from uid {uid}: {e}"));
        }
        let failure = match ran {
            Ok(r) if r.success => None,
            Ok(r) => Some(r.how),
            Err(e) => Some(e),
        };
        if let Some(how) = failure {
            match std::fs::read_to_string(&guardian_log) {
                Ok(t) => {
                    step.say("The guardian's log:");
                    step.say(t.trim_end());
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    step.say(format!("The guardian wrote no log ({})", guardian_log.display()));
                }
                Err(e) => step.say(format!("The guardian's log {} cannot be read: {e}", guardian_log.display())),
            }
            text.push_str(&format!("| `{TESTS}` | uid {uid} | failed ({how}) | {took} s |\n"));
            write_summary(&mut step, &summary, &text);
            return step.fail(
                format!("`{TESTS}` failed as uid {uid} ({how}, {took} s): {}.", argv.join(" ")),
                "run the same command in the CI image to see it.",
            );
        }
        text.push_str(&format!("| `{TESTS}` | uid {uid} | passed | {took} s |\n"));
        write_summary(&mut step, &summary, &text);
        step.say(format!("The guardian's acting tests passed as uid {uid}"));
        0
    })
}

/// The file in which `tell` lets the tests say that they could not look; `None` when there is none to write.
fn told(tell: Tell<'_>) -> Option<PathBuf> {
    let mut command = paddock_proc::command("env");
    tell(&mut command);
    let mut set = command.get_envs();
    set.find_map(|(name, file)| (name == not_measured::VAR).then_some(file).flatten())
        .map(PathBuf::from)
}

fn flush(step: &mut Step<'_>, log: &mut Vec<u8>) {
    for l in String::from_utf8_lossy(log).lines() {
        step.say(l);
    }
    log.clear();
}

/// Appends to the job's summary file (`/dev/null` without one). A summary that cannot be written is said and never fails the step.
fn write_summary(step: &mut Step<'_>, path: &Path, text: &str) {
    let written = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .and_then(|mut f| f.write_all(text.as_bytes()));
    if let Err(e) = written {
        step.say(format!("::warning::the job's summary {} cannot be written: {e}", path.display()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// ER-27: an `id -u` that dies is named with its signal and its last words, not as "`id -u` said ''".
    #[cfg(unix)]
    #[test]
    fn an_id_probe_that_dies_says_how_it_ended() {
        let d = crate::ci_host::canonical_tempdir();
        paddock_testkit::StandIn::new(d.path(), "id")
            .answers(paddock_testkit::Actions::new().stderr("id: about to go").kills_itself())
            .install()
            .unwrap();
        let env: HashMap<String, String> = [("PATH".to_string(), format!("{}:/usr/bin:/bin", d.path().display()))].into();
        let got = Real { env: &env }.euid();
        assert_eq!(got, Err("id -u failed (signal 9): id: about to go".to_string()));
    }

    /// What `cargo build --message-format=json` of the stand-in prints (one artifact line, cut to the fields the step reads).
    const STAND_IN_BUILD: &str = "   Compiling paddock-testkit v0.1.0\n{\"reason\":\"compiler-artifact\",\"target\":{\"name\":\"paddock-stand-in\",\"kind\":[\"bin\"]},\"executable\":\"/target/debug/paddock-stand-in\"}\n{\"reason\":\"build-finished\",\"success\":true}\n";

    /// A scripted machine: who runs it, what the programs say, what was started.
    struct Fake {
        euid: u32,
        setpriv: bool,
        build_ok: bool,
        stand_in_said: &'static str,
        fail_filter: Option<&'static str>,
        started: Mutex<Vec<String>>,
        chowned: Mutex<Vec<(PathBuf, u32)>>,
    }

    impl Fake {
        fn new(euid: u32) -> Fake {
            Fake {
                euid,
                setpriv: true,
                build_ok: true,
                stand_in_said: STAND_IN_BUILD,
                fail_filter: None,
                started: Mutex::new(Vec::new()),
                chowned: Mutex::new(Vec::new()),
            }
        }
    }

    impl Machine for Fake {
        fn euid(&self) -> Result<u32, String> {
            Ok(self.euid)
        }
        fn has_program(&self, program: &str) -> bool {
            program != "setpriv" || self.setpriv
        }
        fn run(&self, call: &ToolCall, _: &mut dyn Write) -> Result<Ran, String> {
            self.started.lock().unwrap().push(call.display());
            let cargo = call.display().starts_with("cargo ");
            let failed = self.fail_filter.is_some_and(|f| call.display().ends_with(f)) || (cargo && !self.build_ok);
            Ok(Ran {
                success: !failed,
                code: Some(if failed { 101 } else { 0 }),
                how: if failed { "exit 101".into() } else { "exit 0".into() },
                gave_up: false,
                stdout: Ok(String::new()),
                stderr: if call.display().starts_with("cargo build ") {
                    self.stand_in_said.to_string()
                } else {
                    String::new()
                },
            })
        }
        fn chown(&self, path: &Path, uid: u32) -> Result<(), String> {
            self.chowned.lock().unwrap().push((path.to_path_buf(), uid));
            Ok(())
        }
    }

    fn env(dir: &Path) -> HashMap<String, String> {
        [
            ("TMPDIR".to_string(), dir.display().to_string()),
            ("GITHUB_STEP_SUMMARY".to_string(), dir.join("summary").display().to_string()),
        ]
        .into()
    }

    fn go(f: &Fake, extra: &[(&str, &str)]) -> (i32, String, String) {
        let dir = super::super::canonical_tempdir();
        let mut e = env(dir.path());
        e.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        let mut out = Vec::new();
        let code = run_with(f, &e, &crate::ci_runs::step::asking, &mut out);
        (
            code,
            String::from_utf8(out).unwrap(),
            std::fs::read_to_string(dir.path().join("summary")).unwrap_or_default(),
        )
    }

    #[test]
    fn the_build_and_the_tests_get_the_toolchain_cache_and_image_variables_and_no_token() {
        let wanted = [
            "PATH",
            "HOME",
            "CARGO_HOME",
            "CARGO_TARGET_DIR",
            "CARGO_BUILD_JOBS",
            "CARGO_INCREMENTAL",
            "RUSTUP_HOME",
            "RUSTUP_TOOLCHAIN",
            "RUSTFLAGS",
            "RUSTDOCFLAGS",
            "RUSTC_WRAPPER",
            "SCCACHE_SERVER_PORT",
            "SCCACHE_REDIS_ENDPOINT",
            "TMPDIR",
            "DUCKDB_LIB_DIR",
            "DUCKDB_INCLUDE_DIR",
            "CHROMIUM_TEST_PATH",
            "PADDOCK_BROWSER_NO_SANDBOX",
            "PADDOCK_TEST_UID",
            "PADDOCK_PROC_GUARDIAN_LOG",
            "PADDOCK_STAND_IN_BIN",
        ];
        let secrets = ["GITHUB_TOKEN", "PADDOCK_DEV_TOKEN", "BUILD_INPUTS_TOKEN", "ACTIONS_RUNTIME_TOKEN"];
        let parent: HashMap<String, String> = wanted
            .iter()
            .chain(secrets.iter())
            .map(|k| (k.to_string(), "v".to_string()))
            .collect();
        let kept: Vec<String> = ToolCall::new("x")
            .pass(child_pass())
            .child_env(&parent)
            .into_iter()
            .map(|(k, _)| k)
            .collect();
        for k in wanted {
            assert!(kept.iter().any(|x| x == k), "{k} reaches cargo and the tests: {kept:?}");
        }
        for k in secrets {
            assert!(!kept.iter().any(|x| x == k), "{k} never reaches them: {kept:?}");
        }
    }

    #[test]
    fn as_root_the_tests_run_as_the_configured_user_through_setpriv_with_a_private_folder_given_to_it() {
        let f = Fake::new(0);
        let (code, out, summary) = go(&f, &[("PADDOCK_TEST_UID", "4242")]);
        assert_eq!(code, 0, "{out}");
        let started = f.started.lock().unwrap().clone();
        assert!(
            started[0]
                .starts_with("cargo nextest archive --all-features -p paddock-proc -p paddock-chromium -p paddock-run --archive-file "),
            "{started:?}"
        );
        // ci.yml 8359: as uid 65534 the test kit could not compile its stand-in into root's build folder. It is built here, as
        // root, before the tests drop to the user, and named to them.
        assert!(
            started[1].starts_with("cargo build -p paddock-testkit --bin paddock-stand-in --message-format=json"),
            "{started:?}"
        );
        // One nextest run from the archive, with the repo's ci profile, as the user; nothing builds after the drop.
        assert!(
            started[2].starts_with("setpriv --reuid=4242 --regid=4242 --clear-groups --no-new-privs -- env TMPDIR="),
            "{}",
            started[2]
        );
        assert!(started[2].contains(" cargo nextest run --archive-file "), "{}", started[2]);
        assert!(started[2].contains(" --profile ci --no-tests=fail -E "), "{}", started[2]);
        assert!(
            started[2].contains("PADDOCK_PROC_GUARDIAN_LOG=") && started[2].ends_with(&format!("'{FILTERSET}'")),
            "{}",
            started[2]
        );
        assert!(
            started[2].contains(" PADDOCK_STAND_IN_BIN=/target/debug/paddock-stand-in "),
            "{}",
            started[2]
        );
        assert_eq!(started.len(), 3, "{started:?}");
        let chowned = f.chowned.lock().unwrap().clone();
        // The folder nextest extracts the archive into and the private one around it; after the tests both come back, the outer one first.
        let uids: Vec<u32> = chowned.iter().map(|c| c.1).collect();
        assert_eq!(uids, [4242, 4242, 4242, 0, 0]);
        // The file in which the tests say that they could not look is the user's too, and they are told its name.
        let (said, inner, outer) = (&chowned[0].0, &chowned[1].0, &chowned[2].0);
        assert!(said.starts_with(outer), "{chowned:?}");
        assert!(
            started[2].contains(&format!(" PADDOCK_NOT_MEASURED_FILE={} cargo nextest run ", said.display())),
            "{}",
            started[2]
        );
        assert!(inner.starts_with(outer) && inner != outer, "{chowned:?}");
        assert_eq!((&chowned[3].0, &chowned[4].0), (outer, inner));
        assert!(out.contains("Running as uid 4242: setpriv "), "{out}");
        assert!(out.ends_with("The guardian's acting tests passed as uid 4242\n"), "{out}");
        assert!(summary.contains("| `guardian::` | uid 4242 | passed |"), "{summary}");
    }

    #[test]
    fn as_a_user_the_tests_run_directly_as_that_user_and_the_default_uid_is_nobody() {
        let f = Fake::new(501);
        let (code, out, _) = go(&f, &[("PADDOCK_TEST_UID", "4242")]);
        assert_eq!(code, 0, "{out}");
        let started = f.started.lock().unwrap().clone();
        assert!(started[2].starts_with("env TMPDIR="), "no setpriv: {}", started[2]);
        assert!(out.contains("Running as uid 501: env "), "{out}");
        assert!(f.chowned.lock().unwrap().is_empty());
        let (_, out, _) = go(&Fake::new(0), &[]);
        assert!(out.contains("Running as uid 65534: setpriv --reuid=65534"), "{out}");
    }

    /// What a link points to was never the tests', so it does not change its owner.
    #[cfg(unix)]
    #[test]
    fn the_way_back_enters_no_link_to_a_folder_outside() {
        let (private, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::create_dir(outside.path().join("behind")).unwrap();
        let inner = private.path().join("inner");
        std::fs::create_dir(&inner).unwrap();
        std::os::unix::fs::symlink(outside.path(), inner.join("link")).unwrap();
        let f = Fake::new(0);
        take_back(&f, private.path()).unwrap();
        let chowned = f.chowned.lock().unwrap().clone();
        assert_eq!(chowned, [(private.path().to_path_buf(), 0), (inner, 0)]);
    }

    #[test]
    fn a_summary_that_cannot_be_written_is_said_and_fails_nothing() {
        // A folder is no file that takes a line.
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().display().to_string();
        let (code, out, _) = go(&Fake::new(501), &[("GITHUB_STEP_SUMMARY", &path)]);
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("the job's summary") && out.contains("cannot be written"), "{out}");
        assert!(!go(&Fake::new(501), &[]).1.contains("cannot be written"));
    }

    #[test]
    fn a_stand_in_the_job_names_is_kept_and_no_other_is_built() {
        let f = Fake::new(0);
        let (code, out, _) = go(&f, &[("PADDOCK_STAND_IN_BIN", "/opt/kit/paddock-stand-in")]);
        assert_eq!(code, 0, "{out}");
        let started = f.started.lock().unwrap().clone();
        assert!(!started.iter().any(|c| c.starts_with("cargo build ")), "{started:?}");
        assert!(
            started[1..]
                .iter()
                .all(|c| c.contains(" PADDOCK_STAND_IN_BIN=/opt/kit/paddock-stand-in ")),
            "{started:?}"
        );
    }

    #[test]
    fn the_stand_in_names_are_the_test_kits() {
        assert_eq!(STAND_IN_BIN, paddock_testkit::stand_in::STAND_IN_BIN);
        assert_eq!(STAND_IN_ENV, paddock_testkit::stand_in::STAND_IN_ENV);
    }

    #[test]
    fn the_stand_in_is_the_executable_of_its_artifact_line() {
        assert_eq!(stand_in_of(STAND_IN_BUILD), Some("/target/debug/paddock-stand-in".to_string()));
        assert_eq!(stand_in_of("   Compiling only\n"), None);
        let other = "{\"reason\":\"compiler-artifact\",\"target\":{\"name\":\"paddock-testkit\"},\"executable\":null}\n";
        assert_eq!(stand_in_of(other), None);
    }

    #[test]
    fn every_failure_is_one_error_line_with_the_command_and_the_next_step() {
        let mut no_setpriv = Fake::new(0);
        no_setpriv.setpriv = false;
        let (code, out, _) = go(&no_setpriv, &[]);
        assert_eq!(code, 1);
        assert_eq!(
            out,
            "::error::guardian-as-user: setpriv (util-linux) is missing, so the tests cannot run as uid 65534. Next step: install util-linux in the image.\n"
        );
        let mut broken = Fake::new(501);
        broken.build_ok = false;
        let (code, out, _) = go(&broken, &[]);
        assert_eq!(code, 1);
        assert_eq!(out.lines().filter(|l| l.starts_with("::error::")).count(), 1, "{out}");
        assert!(
            out.contains("::error::guardian-as-user: cargo nextest archive failed (output above); fix the build first"),
            "{out}"
        );
        let mut unread = Fake::new(501);
        unread.stand_in_said = "(what it wrote is not known: stand-in.log cannot be read: gone)\n";
        let (code, out, _) = go(&unread, &[]);
        assert_eq!(code, 1);
        assert!(
            out.contains("cargo built no paddock-stand-in; its output ends with: (what it wrote is not known: "),
            "{out}"
        );
        let mut red = Fake::new(501);
        red.fail_filter = Some("a_killed_test))'");
        let (code, out, summary) = go(&red, &[]);
        assert_eq!(code, 1);
        assert!(out.contains("The guardian wrote no log ("), "{out}");
        assert!(
            out.contains("::error::guardian-as-user: `guardian::` failed as uid 501 (exit 101, "),
            "{out}"
        );
        assert!(out.contains("run the same command in the CI image to see it."), "{out}");
        assert!(summary.contains("| `guardian::` | uid 501 | failed (exit 101) |"), "{summary}");
        let (code, out, _) = go(&Fake::new(501), &[("PADDOCK_TEST_UID", "nobody")]);
        assert_eq!(code, 1);
        assert!(out.contains("PADDOCK_TEST_UID is 'nobody', not a user id ("), "{out}");
    }
}

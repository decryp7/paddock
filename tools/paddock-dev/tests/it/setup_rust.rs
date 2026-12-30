//! `dev ci setup-rust` on a scratch runner: the host runner's slots and budgets, a container with and without the `/sccache` mount, Redis,
//! a server that does not start or answer, wrong inputs, no sccache at all, and a pinned copy already in the tool cache. What the command
//! wrote to `$GITHUB_ENV` and `$GITHUB_PATH`, its exit code and every call of the shim sccache (its arguments and the variables that
//! decide its server) are recorded in `tests/golden/setup-rust/<test>.txt` (see [`record`]): they are what the command and the shell
//! steps it replaced (670, part 11: deleted) agreed on while both existed. Unix only: the Windows runner runs the real thing on every run.
// windows-twin: none: waived until 2026-12-31; the shim sccache is a shell script and a Windows twin needs a compiled shim
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_testkit::{Actions, Case, Exec, StandIn};
use sha2::Digest;
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    paddock_env::winpath::real(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// One case: a scratch runner (home, temp, tool cache, the job's env and path files) and a shim sccache.
struct Runner {
    root: PathBuf,
    bin: PathBuf,
    calls: PathBuf,
    /// The timeout guards that its calls started and no test has stopped yet, by port.
    guards: std::cell::RefCell<Vec<u16>>,
    _dir: tempfile::TempDir,
}

/// A guard outlives the call that started it, so a test that fails or forgets it would leave one on the machine for hours.
impl Drop for Runner {
    fn drop(&mut self) {
        for port in self.guards.take() {
            send_stop(port).unwrap_or_else(|e| eprintln!("the guard on port {port} may still run: {e}"));
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Result {
    code: i32,
    env: String,
    path: String,
    calls: String,
    out: String,
    /// What the sccache children saw of PADDOCK_DEV_TOKEN (not compared: the shell passes everything on).
    tokens: String,
}

impl Runner {
    /// `shim`: how the fake sccache answers (`None`: no sccache on PATH).
    fn new(shim: Option<Fail>) -> Runner {
        let dir = tempfile::tempdir().unwrap();
        let root = paddock_env::winpath::real(dir.path()).unwrap();
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for d in ["home", "temp", "tools"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let calls = root.join("calls");
        if let Some(shim) = shim {
            write_shim(&bin.join("sccache"), &calls, shim);
        }
        // apt-get and sudo always have shims first on PATH, so no test can reach the machine's own.
        let log = |name: &str| Actions::new().appends_with(&calls.display().to_string(), &format!("{name} {{args}}\n"));
        StandIn::new(&bin, "sudo")
            .answers(log("sudo").execs(&Exec::call_arguments()))
            .install()
            .unwrap();
        StandIn::new(&bin, "apt-get").answers(log("apt-get")).install().unwrap();
        Runner {
            root,
            bin,
            calls,
            guards: std::cell::RefCell::default(),
            _dir: dir,
        }
    }

    fn base_env(&self, extra: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut env: Vec<(String, String)> = [
            ("PATH", format!("{}:/usr/bin:/bin", self.bin.display())),
            ("HOME", self.root.join("home").display().to_string()),
            // The command keeps Cargo's downloads of $CARGO_HOME in the lane's folder (a link, and a real folder moved away): the job's own
            // CARGO_HOME in the environment that runs this test (CI's container has /usr/local/cargo) must never be the one it works on
            // (ER-14; run 11324, job 82430: a dangling link left in /usr/local/cargo made the next step's cargo deny fail).
            ("CARGO_HOME", self.root.join("cargo-home").display().to_string()),
            // Nor the kept mount of the machine that runs the test (a Linux CI container has /sccache, with the lanes of the jobs running at the
            // same time): the default is a folder that does not exist. A test that wants a mount names its own.
            ("PADDOCK_SCCACHE_MOUNT", self.root.join("no-mount").display().to_string()),
            ("TMPDIR", self.root.join("temp").display().to_string()),
            ("RUNNER_TEMP", self.root.join("temp").display().to_string()),
            ("RUNNER_TOOL_CACHE", self.root.join("tools").display().to_string()),
            ("RUNNER_OS", "macOS".to_string()),
            ("PADDOCK_CI_SLOT", "s1".to_string()),
            ("GITHUB_ENV", self.root.join("github-env").display().to_string()),
            ("GITHUB_PATH", self.root.join("github-path").display().to_string()),
            // A secret of the job that sccache, curl and apt-get have no use for: the Rust command never passes it on.
            ("PADDOCK_DEV_TOKEN", "tok-secret".to_string()),
            // No test reaches the network: the Rust download goes here (the shell's install is only run where it never downloads).
            (
                "PADDOCK_SCCACHE_RELEASES",
                format!("file://{}", paddock_testkit::path::text(self.root.join("no-releases"))),
            ),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        for (k, v) in extra {
            env.retain(|(key, _)| key != k);
            // An empty value removes the variable (a job that holds no slot yet).
            if !v.is_empty() {
                env.push((k.to_string(), v.to_string()));
            }
        }
        env
    }

    fn reset(&self) {
        for f in ["github-env", "github-path"] {
            std::fs::write(self.root.join(f), "").unwrap();
        }
        let _ = std::fs::remove_file(&self.calls);
        let _ = std::fs::remove_file(self.root.join("tokens"));
    }

    fn collect(&self, code: i32, out: String) -> Result {
        let read = |p: PathBuf| std::fs::read_to_string(p).unwrap_or_default();
        Result {
            code,
            env: read(self.root.join("github-env")),
            path: read(self.root.join("github-path")),
            calls: read(self.calls.clone()),
            out,
            tokens: read(self.root.join("tokens")),
        }
    }

    fn rust(&self, input: &Input, extra: &[(&str, &str)]) -> Result {
        self.reset();
        // An empty backend leaves the flag out: the command's own default (s3, user decision 2026-11-21) is what runs.
        let backend: Vec<&str> = if input.backend.is_empty() {
            vec![]
        } else {
            vec!["--sccache-backend", input.backend]
        };
        let r = crate::dev_bin::command()
            .args(["ci", "setup-rust"])
            .args(backend)
            .args([
                "--sccache-redis-db",
                input.db,
                "--tauri-linux-deps",
                if input.tauri { "true" } else { "false" },
            ])
            .current_dir(repo())
            // In CI these tests run in a job that has a mark of its own.
            .env_remove("RUNNER_TRACKING_ID")
            .envs(self.base_env(extra))
            .env("PADDOCK_SCCACHE_REDIS_ENDPOINT", input.endpoint)
            .output()
            .unwrap();
        let out = format!("{}{}", String::from_utf8_lossy(&r.stdout), String::from_utf8_lossy(&r.stderr));
        let result = self.collect(r.status.code().unwrap_or(-1), out);
        self.guards.borrow_mut().extend(named_guard_port(&result.env));
        result
    }

    /// Ends the guard of the call that gave `env`, which has to be there still.
    fn stop_guard(&self, env: &str) {
        let port = guard_port(env);
        self.guards.borrow_mut().retain(|p| *p != port);
        send_stop(port).expect("the guard listens");
    }
}

/// How the fake sccache fails: never, or when its first argument is this.
#[derive(Clone, Copy)]
enum Fail {
    Never,
    On(&'static str),
    /// Its server is gone when it is asked.
    Gone,
}

/// A fake sccache at `path` that logs the job's token and its call, prints its version, and fails as `fail` says.
fn write_shim(path: &Path, calls: &Path, fail: Fail) {
    let base = || {
        Actions::new()
            .appends_with(&calls.with_file_name("tokens").display().to_string(), "tok={env:PADDOCK_DEV_TOKEN}\n")
            .appends_with(
                &calls.display().to_string(),
                "{args} port={env:SCCACHE_SERVER_PORT} uds={env:SCCACHE_SERVER_UDS} io={env:SCCACHE_IGNORE_SERVER_IO_ERROR} dir={env:SCCACHE_DIR} size={env:SCCACHE_CACHE_SIZE} redis={env:SCCACHE_REDIS_ENDPOINT} db={env:SCCACHE_REDIS_DB} chain={env:SCCACHE_MULTILEVEL_CHAIN} bucket={env:SCCACHE_BUCKET} idle={env:SCCACHE_IDLE_TIMEOUT} meta={env:AWS_EC2_METADATA_DISABLED} key={env:AWS_ACCESS_KEY_ID} secret={env:AWS_SECRET_ACCESS_KEY} errlog={env:SCCACHE_ERROR_LOG} endpoint={env:SCCACHE_ENDPOINT} ssl={env:SCCACHE_S3_USE_SSL} conf={env:SCCACHE_CONF}\n",
            )
    };
    let mut shim = StandIn::new(path.parent().unwrap(), path.file_name().unwrap().to_str().unwrap())
        .exact_name()
        .answers(base())
        .when_args(&["--version"], base().stdout("sccache 0.22.0"))
        .when_args(&["--show-adv-stats"], base().stdout("Effective cache mode            ReadWrite"))
        .when_args(
            &["--start-server"],
            base().writes_with(&calls.with_file_name("server-env").display().to_string(), "{environ}"),
        );
    match fail {
        Fail::Never => {}
        Fail::On(first) => shim = shim.when_args(&[first], base().exit(1)),
        Fail::Gone => {
            shim = shim
                .when_args(&["--show-adv-stats"], base().stdout("Compile requests                      0"))
                .when_args(
                    &["--show-adv-stats", "--stats-format=json"],
                    base().stdout(r#"{"effective_cache_mode":null}"#),
                );
        }
    }
    shim.install().unwrap();
}

struct Input {
    backend: &'static str,
    endpoint: &'static str,
    db: &'static str,
    tauri: bool,
}

const LOCAL: Input = Input {
    backend: "local",
    endpoint: "",
    db: "",
    tauri: false,
};

thread_local! {
    /// How many answers this test has recorded so far (one section per call of [`same`] or [`record`]).
    static CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Runs the command on `input` and checks what reaches the job (exit code, `$GITHUB_ENV`, `$GITHUB_PATH`, sccache calls) against the
/// recorded answer of this test (`tests/golden/setup-rust/<test>.txt`, one `== call N` section per call, the scratch folder written
/// `<root>`). A changed answer is a reviewed edit made with `PADDOCK_GOLDEN_BLESS=1 cargo nextest run -E 'test(setup_rust::)'` (refused
/// in CI), never by hand.
fn same(runner: &Runner, input: &Input, extra: &[(&str, &str)]) -> Result {
    let rs = runner.rust(input, extra);
    record(runner, &rs);
    rs
}

fn record(runner: &Runner, rs: &Result) {
    let root = runner.root.display().to_string();
    let seen = format!(
        "code: {}\nenv:\n{}path:\n{}calls:\n{}",
        rs.code,
        rs.env.replace(&root, "<root>"),
        rs.path.replace(&root, "<root>"),
        rs.calls.replace(&root, "<root>")
    );
    let name = std::thread::current().name().unwrap_or("unnamed").replace("::", "-");
    let n = CALLS.with(|c| {
        c.set(c.get() + 1);
        c.get()
    });
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/golden/setup-rust/{name}.txt"));
    let section = format!("== call {n}\n{seen}");
    if crate::golden::bless() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut all = if n == 1 {
            String::new()
        } else {
            std::fs::read_to_string(&path).unwrap_or_default()
        };
        all.push_str(&section);
        std::fs::write(&path, all).unwrap();
        return;
    }
    let file = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "no recorded answer {} ({e}): record it with PADDOCK_GOLDEN_BLESS=1 cargo nextest run -E 'test(setup_rust::)'",
            path.display()
        )
    });
    let want = file
        .split("== call ")
        .find(|part| part.starts_with(&format!("{n}\n")))
        .unwrap_or_else(|| panic!("{} has no call {n}", path.display()));
    assert_eq!(
        want.trim_end(),
        section.strip_prefix("== call ").unwrap().trim_end(),
        "the command's answer differs from {} (call {n}); its output was:\n{}",
        path.display(),
        rs.out
    );
}

#[test]
fn a_host_slot_gets_its_own_folder_port_and_share_of_the_budget() {
    let r = Runner::new(Some(Fail::Never));
    let rs = same(&r, &LOCAL, &[]);
    assert!(rs.env.contains("RUSTC_WRAPPER=sccache\nCARGO_INCREMENTAL=0\n"), "{}", rs.env);
    // The variables sccache hashes into every key, as CI's key class and the local shim have them (local_sccache::CI_KEY_ENV).
    for (k, v) in paddock_ci_config::settings::sccache::CI_KEY_ENV {
        assert!(
            rs.env.lines().any(|l| l == format!("{k}={v}")),
            "{k} is exported to every later step: {}",
            rs.env
        );
    }
    assert!(
        !rs.env.contains("__CARGO_"),
        "cargo's build-dir layout is changed on Windows only: {}",
        rs.env
    );
    // The server listens on a unix socket in the job's own folder, never on a port (user decision 677; run 10728): the same
    // line from the shell twin and the Rust command, and every sccache call sees it.
    let socket = format!("{}/temp/paddock-sccache.sock", r.root.display());
    assert!(
        rs.env.contains(&format!("SCCACHE_SERVER_UDS={socket}\n")) && rs.env.contains("/.paddock-ci/sccache-s1\n"),
        "{}",
        rs.env
    );
    assert!(!rs.env.contains("SCCACHE_SERVER_PORT"), "no fixed or slot port is left: {}", rs.env);
    assert!(rs.env.contains("SCCACHE_CACHE_SIZE=10G\n"), "{}", rs.env);
    assert!(rs.calls.contains(&format!("--start-server port= uds={socket} ")), "{}", rs.calls);
    let rs = same(
        &r,
        &LOCAL,
        &[
            ("PADDOCK_CI_SLOT", "s2"),
            ("PADDOCK_CI_SLOTS", "3"),
            ("PADDOCK_CI_SCCACHE_GB", "60"),
        ],
    );
    assert!(
        rs.env.contains("SCCACHE_SERVER_UDS=") && rs.env.contains("SCCACHE_CACHE_SIZE=20G\n"),
        "{}",
        rs.env
    );
    let rs = same(&r, &LOCAL, &[("PADDOCK_CI_SLOTS", "40"), ("PADDOCK_CI_SCCACHE_GB", "not-a-number")]);
    let said = "::warning::PADDOCK_CI_SCCACHE_GB is \"not-a-number\", so 40 GB hold: ";
    assert!(rs.out.contains(said), "{}", rs.out);
}

/// A program that cannot be started at all: the job builds without the cache, as with a server that does not come up, and the log says why.
#[test]
fn an_sccache_that_cannot_be_started_is_named_with_the_reason() {
    let r = Runner::new(None);
    let file = r.bin.join("sccache");
    // The program that should run it is not there, so the system refuses to start it.
    paddock_testkit::exe::write_program(&file, b"#!/no/such/interpreter\n").unwrap();
    let rs = r.rust(&LOCAL, &[]);
    assert_eq!(rs.code, 0, "{}", rs.out);
    assert!(
        rs.env.contains("off:start-failed-twice") && !rs.env.contains("RUSTC_WRAPPER"),
        "{}",
        rs.env
    );
    for said in [
        "::warning::sccache's version is not known: ",
        "::warning::whether an sccache server is left on this job's address is not known: ",
        "sccache: the server could not be started: ",
    ] {
        assert!(rs.out.contains(said), "{said} in {}", rs.out);
    }
}

/// A copy that does not run (a half-written one, or one for another system) is not "no copy": its answer says why it is not used.
#[test]
fn an_sccache_that_fails_when_asked_for_its_version_is_named() {
    let r = Runner::new(None);
    StandIn::new(&r.bin, "sccache").stderr("bad CPU type").exit(126).install().unwrap();
    let rs = r.rust(&LOCAL, &[]);
    let of = format!(
        "::warning::the version of {} is not known: it ended with exit 126. bad CPU type",
        r.bin.join("sccache").display()
    );
    assert!(rs.out.contains(&of), "{}", rs.out);
    let stop = "sccache ended with exit 126: bad CPU type (normal without a server)";
    assert!(rs.out.contains(stop), "{}", rs.out);
}

/// "There is no mount" is said only of a mount that is not there.
#[test]
fn a_mount_that_cannot_be_written_to_is_not_called_absent() {
    let r = Runner::new(Some(Fail::Never));
    let mount = r.root.join("mount");
    std::fs::write(&mount, "a file where the mount should be").unwrap();
    let mount = mount.display().to_string();
    let rs = r.rust(
        &LOCAL,
        &[("RUNNER_OS", "Linux"), ("PADDOCK_CI_SLOT", ""), ("PADDOCK_SCCACHE_MOUNT", &mount)],
    );
    assert_eq!(rs.code, 0, "{}", rs.out);
    assert!(
        rs.out.contains(&format!("::warning::this job cannot write to {mount} (")),
        "{}",
        rs.out
    );
    assert!(!rs.out.contains("no /sccache mount"), "{}", rs.out);
}

/// The checkout and the build folder change with the slot or the work folder; both implementations hand sccache the same base
/// directories and keep the manifest paths verbatim, to the server (its start call) and to every later step.
/// User decision 792b: one rule, "incremental on when the build folder is kept, off when it is fresh". `ci build-folder` marks a kept
/// folder (a host runner's); the Rust command then exports `CARGO_INCREMENTAL=1` and `SCCACHE_ALLOW_INCREMENTAL=1` (cargo turns incremental
/// builds off when `CI` is set, so leaving the pin out gives nothing; sccache refuses an incremental compile without the second one). A
/// release or rule 54 run keeps the pin, and so does the shell twin (release and tag runs), which never sees the marker.
#[test]
fn a_kept_build_folder_builds_incrementally_and_a_fresh_one_or_a_release_pins_it_off() {
    let r = Runner::new(Some(Fail::Never));
    let fresh = same(&r, &LOCAL, &[]);
    assert!(
        fresh.env.lines().any(|l| l == "CARGO_INCREMENTAL=0"),
        "a fresh folder: {}",
        fresh.env
    );
    let kept = r.rust(&LOCAL, &[("PADDOCK_BUILD_FOLDER_KEPT", "1")]);
    assert_eq!(kept.code, 0, "{}", kept.out);
    assert!(kept.env.lines().any(|l| l == "CARGO_INCREMENTAL=1"), "a kept folder: {}", kept.env);
    assert!(kept.env.lines().any(|l| l == "SCCACHE_ALLOW_INCREMENTAL=1"), "{}", kept.env);
    assert!(!kept.env.lines().any(|l| l == "CARGO_INCREMENTAL=0"), "{}", kept.env);
    let others = |env: &str| -> Vec<String> {
        env.lines()
            .filter(|l| !l.starts_with("CARGO_INCREMENTAL") && !l.starts_with("SCCACHE_ALLOW_INCREMENTAL"))
            .map(String::from)
            .collect()
    };
    assert_eq!(others(&kept.env), others(&fresh.env), "nothing else differs");
    assert!(kept.out.contains("builds incrementally"), "the job log says so: {}", kept.out);
    let release = r.rust(&LOCAL, &[("PADDOCK_BUILD_FOLDER_KEPT", "1"), ("PADDOCK_DEV_DOWNLOAD", "0")]);
    assert!(
        release.env.lines().any(|l| l == "CARGO_INCREMENTAL=0"),
        "a release run is never incremental: {}",
        release.env
    );
    assert!(!release.env.contains("ALLOW_INCREMENTAL"), "{}", release.env);
}

#[test]
fn the_checkout_and_build_folder_are_sccache_base_directories_and_the_manifest_paths_stay_verbatim() {
    let r = Runner::new(Some(Fail::Never));
    let extra = [
        ("GITHUB_WORKSPACE", "/w/job-1234/"),
        ("PADDOCK_WORKSPACE", "/ci/src/paddock-checkout-macOS-s1"),
        ("PADDOCK_BUILD_FOLDER", "/ci/target-crates-s1"),
    ];
    let rs = same(&r, &LOCAL, &extra);
    assert!(
        rs.env.contains(
            "SCCACHE_BASEDIRS=/ci/src/paddock-checkout-macOS-s1:/w/job-1234:/ci/target-crates-s1\n\
             SCCACHE_BASEDIRS_VERBATIM_ENV_DEPS=CARGO_MANIFEST_DIR,CARGO_MANIFEST_PATH\n"
        ),
        "{}",
        rs.env
    );
    // Without a checkout variable there is nothing to name: no variable, no empty base.
    let rs = same(&r, &LOCAL, &[]);
    assert!(!rs.env.contains("SCCACHE_BASEDIRS"), "{}", rs.env);
}

/// ADR 0085: a tag run reads nothing kept that a branch job can write. On Linux with the kept mount present a branch job takes a lane and
/// links cargo's downloads there; a release run keeps its compile cache in a folder of the job and writes nothing to the mount (the
/// shell step did this; the guard was lost when the shell went, 670, review of 90480eafdc P1-1).
#[test]
fn a_tag_run_on_linux_keeps_its_cache_in_the_job_and_never_touches_the_mount() {
    let r = Runner::new(Some(Fail::Never));
    let mount = r.root.join("mount");
    std::fs::create_dir_all(&mount).unwrap();
    let mount_text = mount.display().to_string();
    for tag in [
        &[("GITHUB_REF", "refs/tags/dyno-v1.3.0")][..],
        &[("PADDOCK_TAG_REHEARSAL", "1")][..],
        &[("PADDOCK_DEV_DOWNLOAD", "0")][..],
    ] {
        let mut env = vec![
            ("RUNNER_OS", "Linux"),
            ("PADDOCK_SCCACHE_MOUNT", mount_text.as_str()),
            ("PADDOCK_CI_SLOT", "s1"),
        ];
        env.extend_from_slice(tag);
        let rs = same(&r, &LOCAL, &env);
        assert_eq!(rs.code, 0, "{tag:?}: {}", rs.out);
        let dir = rs.env.lines().find_map(|l| l.strip_prefix("SCCACHE_DIR=")).unwrap_or("");
        assert!(
            dir.contains("/temp/sccache") && !dir.starts_with(&mount_text),
            "{tag:?}: the cache is the job's own folder, not the mount: {}",
            rs.env
        );
        assert!(!rs.env.contains("PADDOCK_CI_LANE"), "{tag:?}: no lane is taken: {}", rs.env);
        assert!(
            std::fs::read_dir(&mount).unwrap().next().is_none(),
            "{tag:?}: nothing is written to the mount: {:?}",
            std::fs::read_dir(&mount).unwrap().map(|e| e.unwrap().path()).collect::<Vec<_>>()
        );
        assert!(
            !rs.env.contains(&format!("{mount_text}/cargo")),
            "{tag:?}: cargo's downloads are not linked to the mount: {}",
            rs.env
        );
    }
}

#[test]
fn a_container_lane_gets_its_own_folder_on_the_mount_never_the_mount_itself() {
    let r = Runner::new(Some(Fail::Never));
    let mount = r.root.join("mount");
    std::fs::create_dir_all(&mount).unwrap();
    let mount = mount.display().to_string();
    // Both implementations, the lane an earlier step took: its folder and its fixed size (10 GB).
    let rs = same(
        &r,
        &LOCAL,
        &[("RUNNER_OS", "Linux"), ("PADDOCK_SCCACHE_MOUNT", &mount), ("PADDOCK_CI_SLOT", "s3")],
    );
    assert!(
        rs.env.contains(&format!("SCCACHE_DIR={mount}/sccache-s3\n")) && rs.env.contains("SCCACHE_CACHE_SIZE=10G\n"),
        "{}",
        rs.env
    );
    assert!(
        !rs.env.contains(&format!("SCCACHE_DIR={mount}\n")),
        "never the mount root: {}",
        rs.env
    );
    // A lane's size is fixed: no count of slots or budget variable divides it (a number the machine knows is never typed here).
    let rs = same(
        &r,
        &LOCAL,
        &[
            ("RUNNER_OS", "Linux"),
            ("PADDOCK_SCCACHE_MOUNT", &mount),
            ("PADDOCK_CI_SLOT", "s2"),
            ("PADDOCK_CI_SLOTS", "3"),
            ("PADDOCK_CI_SCCACHE_GB", "60"),
        ],
    );
    assert!(
        rs.env.contains("/sccache-s2\n") && rs.env.contains("SCCACHE_CACHE_SIZE=10G\n"),
        "{}",
        rs.env
    );
    let absent = r.root.join("absent").display().to_string();
    let rs = same(&r, &LOCAL, &[("RUNNER_OS", "Linux"), ("PADDOCK_SCCACHE_MOUNT", &absent)]);
    assert!(rs.env.contains("/temp/sccache\n"), "{}", rs.env);
    // A job without a lane says what it saw as well (the log is how the next run is understood).
    assert!(
        rs.out
            .lines()
            .any(|l| l.starts_with("sccache: this job has no lane (cores ") && l.contains("memory")),
        "{}",
        rs.out
    );
    assert!(rs.out.contains("::warning::no /sccache mount in this container"), "{}", rs.out);
}

#[test]
fn a_container_job_without_a_slot_takes_a_lane_and_two_jobs_never_share_one() {
    // The Rust command only: it takes the lane itself with the slot holder (the shell asks ./dev for the same), records it in
    // $GITHUB_ENV, and a second job at the same time gets another lane and so another folder (ER-33: a second job that got the
    // same folder is what this test would show red).
    let r = Runner::new(Some(Fail::Never));
    let mount = r.root.join("mount");
    std::fs::create_dir_all(&mount).unwrap();
    let mount = mount.display().to_string();
    let extra = [
        ("RUNNER_OS", "Linux"),
        ("PADDOCK_SCCACHE_MOUNT", mount.as_str()),
        ("PADDOCK_CI_SLOT", ""),
    ];
    let first = r.rust(&LOCAL, &extra);
    assert_eq!(first.code, 0, "{}", first.out);
    assert!(first.env.contains(&format!("SCCACHE_DIR={mount}/sccache-s1\n")), "{}", first.env);
    assert!(
        first.env.contains("PADDOCK_CI_SLOT=s1\n"),
        "the lane is kept for the job's later steps: {}",
        first.env
    );
    assert!(
        first.env.contains(&format!("PADDOCK_CI_LANE_ROOT={mount}/lanes\n"))
            && first.env.contains("PADDOCK_CI_LANE_LOCK=")
            && first.env.contains("PADDOCK_CI_LANE_TOKEN="),
        "the end-of-job check needs the lane's root, the lock file's identity and the job's own token: {}",
        first.env
    );
    // A second job: its own temp folder, the first job's still there (its holder keeps s1).
    let other = Runner::new(Some(Fail::Never));
    let second = other.rust(&LOCAL, &extra);
    assert_eq!(second.code, 0, "{}", second.out);
    assert!(second.env.contains(&format!("SCCACHE_DIR={mount}/sccache-s2\n")), "{}", second.env);
}

#[test]
#[cfg(unix)]
fn a_container_lane_keeps_cargos_downloads_in_its_own_folder_and_the_next_job_finds_them() {
    // The Rust command only (a release or tag run keeps the shell steps and downloads as before). ER-33: a job whose link is missing
    // would show `outcome=` nothing, and the crate written through the link would not be in the lane's folder.
    let r = Runner::new(Some(Fail::Never));
    let mount = r.root.join("mount");
    let kept = mount.join("cargo-s2");
    let crate_dir = "registry/cache/index.crates.io-1949cf8c6b5b557f";
    std::fs::create_dir_all(kept.join(crate_dir)).unwrap();
    std::fs::write(kept.join(crate_dir).join("serde-1.0.0.crate"), b"kept by an earlier job").unwrap();
    // A crate no lockfile of the checkout names (a build script of a branch run wrote it): removed before any build reads it (ER-51).
    std::fs::write(kept.join(crate_dir).join("planted-9.9.9.crate"), b"not named by any lockfile").unwrap();
    // The checkout's lockfile names the first one's hash.
    let workspace = r.root.join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let sum: String = sha2::Sha256::digest(b"kept by an earlier job")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    std::fs::write(
        workspace.join("Cargo.lock"),
        format!(
            "version = 4\n\n[[package]]\nname = \"serde\"\nversion = \"1.0.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"{sum}\"\n"
        ),
    )
    .unwrap();
    let cargo_home = r.root.join("cargo");
    let (mount, cargo_home, workspace) = (
        mount.display().to_string(),
        cargo_home.display().to_string(),
        workspace.display().to_string(),
    );
    let extra = [
        ("RUNNER_OS", "Linux"),
        ("PADDOCK_SCCACHE_MOUNT", mount.as_str()),
        ("PADDOCK_CI_SLOT", "s2"),
        ("CARGO_HOME", cargo_home.as_str()),
        ("GITHUB_WORKSPACE", workspace.as_str()),
    ];
    let first = r.rust(&LOCAL, &extra);
    assert_eq!(first.code, 0, "{}", first.out);
    assert!(first.out.contains(&format!("cap_mb=3221 dir={mount}/cargo-s2")), "{}", first.out);
    assert!(
        first
            .out
            .contains("cargo-downloads: lane=s2 outcome=hit crates=2 mb=0 adopted=0 verified=1 bad=0 unnamed=1 verify_ms="),
        "{}",
        first.out
    );
    for name in ["index", "cache"] {
        let link = std::path::Path::new(&cargo_home).join("registry").join(name);
        assert_eq!(
            std::fs::read_link(&link).unwrap(),
            std::path::Path::new(&mount).join("cargo-s2/registry").join(name)
        );
    }
    assert!(
        !std::path::Path::new(&cargo_home)
            .join(crate_dir)
            .join("planted-9.9.9.crate")
            .try_exists()
            .unwrap(),
        "the crate no lockfile names is gone"
    );
    assert!(
        paddock_testkit::path::is_file(std::path::Path::new(&cargo_home).join(crate_dir).join("serde-1.0.0.crate")),
        "the job reads the kept crate through Cargo's own path"
    );
    assert!(
        !std::path::Path::new(&cargo_home).join("registry/src").try_exists().unwrap(),
        "unpacked sources stay in the job"
    );
    // A lane with nothing kept is a miss, and the compile cache's folder is not the cargo folder.
    let other = Runner::new(Some(Fail::Never));
    let second = other.rust(&LOCAL, &[extra[0], extra[1], ("PADDOCK_CI_SLOT", "s9"), extra[3], extra[4]]);
    assert!(
        second.out.contains("cargo-downloads: lane=s9 outcome=miss crates=0"),
        "{}",
        second.out
    );
    assert!(second.env.contains(&format!("SCCACHE_DIR={mount}/sccache-s9\n")), "{}", second.env);
}

#[test]
#[cfg(unix)]
fn a_test_run_of_the_command_works_on_its_own_cargo_home_never_the_one_of_the_environment_it_runs_in() {
    // Run 11324 (job 82430): every other test of this file ran the command with the runner container's CARGO_HOME inherited, so
    // /usr/local/cargo/registry/{index,cache} became links into a test's folder that was deleted afterwards, and the next step's
    // `cargo deny` failed with "File exists". The environment the tests build names a CARGO_HOME of their own.
    let r = Runner::new(Some(Fail::Never));
    let mount = r.root.join("mount");
    std::fs::create_dir_all(&mount).unwrap();
    let mount = mount.display().to_string();
    // A checkout with a lockfile (an empty one is one): without any, nothing can be checked and nothing is linked.
    std::fs::create_dir_all(r.root.join("workspace")).unwrap();
    std::fs::write(r.root.join("workspace/Cargo.lock"), "version = 4\n").unwrap();
    let workspace = r.root.join("workspace").display().to_string();
    let extra = [
        ("RUNNER_OS", "Linux"),
        ("PADDOCK_SCCACHE_MOUNT", mount.as_str()),
        ("PADDOCK_CI_SLOT", "s1"),
        ("GITHUB_WORKSPACE", workspace.as_str()),
    ];
    let own = r.base_env(&extra).into_iter().find(|(k, _)| k == "CARGO_HOME").map(|(_, v)| v);
    assert_eq!(
        own,
        Some(r.root.join("cargo-home").display().to_string()),
        "the tests' environment names its own CARGO_HOME"
    );
    let rs = r.rust(&LOCAL, &extra);
    assert_eq!(rs.code, 0, "{}", rs.out);
    assert!(
        r.root.join("cargo-home/registry/cache").symlink_metadata().unwrap().is_symlink(),
        "the link is made in that folder: {}",
        rs.out
    );
}

#[test]
fn a_linux_run_with_only_the_tests_environment_names_no_path_outside_the_tests_folder() {
    // Class guard (run 11324: CARGO_HOME; the review of cc33090778: the kept mount). A Linux CI container has /sccache, with the lanes
    // of the jobs running beside this test, and /usr/local/cargo: the command measures, links into and may clear what it finds there.
    // With RUNNER_OS=Linux and only the environment the tests build, every absolute path the command prints or writes to $GITHUB_ENV is
    // below the test's own root, or one of the few system names it reports about the machine.
    let r = Runner::new(Some(Fail::Never));
    // The checkout is the one variable of the job's own that the tests name per test (the real repository would be searched without it).
    let workspace = r.root.join("workspace").display().to_string();
    std::fs::create_dir_all(&workspace).unwrap();
    let extra = [
        ("RUNNER_OS", "Linux"),
        ("PADDOCK_CI_SLOT", ""),
        ("GITHUB_WORKSPACE", workspace.as_str()),
    ];
    let env = r.base_env(&extra);
    let named = |k: &str| env.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
    let root = r.root.display().to_string();
    for k in ["HOME", "CARGO_HOME", "PADDOCK_SCCACHE_MOUNT", "RUNNER_TEMP"] {
        assert!(
            named(k).is_some_and(|v| v.starts_with(&root)),
            "{k} is {:?}, not below {root}",
            named(k)
        );
    }
    assert!(
        !std::path::Path::new(&named("PADDOCK_SCCACHE_MOUNT").unwrap()).try_exists().unwrap(),
        "the default mount does not exist"
    );
    let rs = r.rust(&LOCAL, &extra);
    assert_eq!(rs.code, 0, "{}", rs.out);
    // What the message says about the mount is text, not a path the command works on.
    let allowed = |t: &str| t.starts_with(&root) || ["/proc/meminfo", "/sccache", "/dev/null"].contains(&t);
    let tokens: Vec<String> = format!("{}\n{}", rs.out, rs.env)
        .split(|c: char| c.is_whitespace() || "()\"'=,;:".contains(c))
        .filter(|t| t.starts_with('/') && t.len() > 1 && !allowed(t))
        .map(str::to_string)
        .collect();
    assert!(tokens.is_empty(), "paths outside the test's folder: {tokens:?}\n{}", rs.out);
}

#[test]
#[cfg(unix)]
fn without_any_lockfile_nothing_is_linked_the_lane_is_left_alone_and_the_warning_names_the_searched_folder() {
    let r = Runner::new(Some(Fail::Never));
    let mount = r.root.join("mount");
    let kept = mount.join("cargo-s1/registry/cache/index.crates.io-x");
    std::fs::create_dir_all(&kept).unwrap();
    std::fs::write(kept.join("a-1.0.0.crate"), b"kept").unwrap();
    let mount = mount.display().to_string();
    let workspace = r.root.join("workspace").display().to_string();
    std::fs::create_dir_all(&workspace).unwrap();
    let rs = r.rust(
        &LOCAL,
        &[
            ("RUNNER_OS", "Linux"),
            ("PADDOCK_SCCACHE_MOUNT", mount.as_str()),
            ("PADDOCK_CI_SLOT", "s1"),
            ("GITHUB_WORKSPACE", workspace.as_str()),
        ],
    );
    assert_eq!(rs.code, 0, "{}", rs.out);
    assert!(
        rs.out
            .contains(&format!("::warning::cargo-downloads: no Cargo.lock below {workspace}")),
        "{}",
        rs.out
    );
    assert!(!r.root.join("cargo-home/registry/cache").try_exists().unwrap(), "nothing is linked");
    assert!(
        paddock_testkit::path::is_file(kept.join("a-1.0.0.crate")),
        "the lane is not wiped for want of a lockfile"
    );
}

#[test]
fn with_more_jobs_than_any_earlier_count_each_job_gets_its_own_lane_and_says_what_it_saw() {
    // No count of lanes exists: the first free lane by lock, else the next one. Twelve jobs at once (more than any count this
    // repository ever declared: 3, 4, 6, 8) get twelve different lanes and none is refused or runs without one.
    let first = Runner::new(Some(Fail::Never));
    let mount = first.root.join("mount");
    std::fs::create_dir_all(&mount).unwrap();
    let mount = mount.display().to_string();
    let extra = [
        ("RUNNER_OS", "Linux"),
        ("PADDOCK_SCCACHE_MOUNT", mount.as_str()),
        ("PADDOCK_CI_SLOT", ""),
    ];
    let mut lanes = Vec::new();
    let mut held = Vec::new(); // a job's holder lives as long as its folder: keep every job until the end
    for n in 0..12 {
        let job = if n == 0 { None } else { Some(Runner::new(Some(Fail::Never))) };
        let rs = job.as_ref().unwrap_or(&first).rust(&LOCAL, &extra);
        assert_eq!(rs.code, 0, "job {n}: {}", rs.out);
        let lane = rs
            .env
            .lines()
            .find_map(|l| l.strip_prefix("PADDOCK_CI_SLOT="))
            .unwrap_or_default()
            .to_string();
        assert!(
            !lane.is_empty() && !lanes.contains(&lane),
            "job {n} got lane '{lane}', taken: {lanes:?}\n{}",
            rs.out
        );
        assert!(rs.env.contains(&format!("SCCACHE_DIR={mount}/sccache-{lane}\n")), "{}", rs.env);
        assert!(
            rs.out
                .lines()
                .any(|l| l.starts_with(&format!("sccache: this job holds lane {lane} on {mount} (cores ")) && l.contains("memory")),
            "one log line says the lane and what the job saw: {}",
            rs.out
        );
        assert!(!rs.out.contains("slots are busy"), "{}", rs.out);
        lanes.push(lane);
        held.push(job);
    }
}

/// `dir` and every folder below it were last changed `days` days ago.
fn age_folders(dir: &Path, days: u64) {
    let t = std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86_400);
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        if e.file_type().unwrap().is_dir() {
            age_folders(&e.path(), days);
        }
    }
    std::fs::File::open(dir).unwrap().set_modified(t).unwrap();
}

#[test]
fn a_lane_removes_what_older_jobs_left_at_the_mount_root_and_never_the_lanes_or_a_young_folder() {
    // ADR 0111: the mount's root held sccache's cache, paddock-dev/, npm/ and angular/. Once a lane is held they go, but only when
    // idle for a day (an older-style job still running keeps them young), and never lanes/ or sccache-*.
    let r = Runner::new(Some(Fail::Never));
    let mount = r.root.join("mount");
    let put = |rel: &str| {
        let p = mount.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b"x").unwrap();
    };
    for rel in [
        "paddock-dev/bin/h/tool",
        "npm/_cacache/x",
        "a/b/c/entry",
        "b/shut/entry",
        "angular/e2e/y",
        "sccache-s3/a/b/c/entry",
        "lanes/s3.lock",
        "unrelated/file",
    ] {
        put(rel);
    }
    for old in ["paddock-dev", "npm", "a", "b", "sccache-s3", "lanes", "unrelated"] {
        age_folders(&mount.join(old), 3);
    }
    // angular/ is young: a job of the old design is using it right now. Whether one uses b/ cannot be looked at.
    let shut = mount.join("b/shut");
    let _shut = paddock_testkit::shut_folder(&shut, 0o000);
    let may_look = std::fs::read_dir(&shut).is_ok();
    let mount_text = mount.display().to_string();
    let extra = [
        ("RUNNER_OS", "Linux"),
        ("PADDOCK_SCCACHE_MOUNT", mount_text.as_str()),
        ("PADDOCK_CI_SLOT", ""),
    ];
    let rs = r.rust(&LOCAL, &extra);
    assert_eq!(rs.code, 0, "{}", rs.out);
    for gone in ["paddock-dev", "npm", "a"] {
        assert!(
            !mount.join(gone).try_exists().unwrap(),
            "{gone} was left by an older job and idle: {}",
            rs.out
        );
    }
    assert!(
        mount.join("angular/e2e/y").try_exists().unwrap(),
        "a young folder stays: an older job may be using it"
    );
    for kept in ["sccache-s3/a/b/c/entry", "unrelated/file"] {
        assert!(
            mount.join(kept).try_exists().unwrap(),
            "{kept} is not in the list of what is removed"
        );
    }
    assert!(paddock_testkit::path::is_dir(mount.join("lanes")), "the slot locks stay");
    assert!(
        rs.out.contains("removed what older jobs left at the root") && rs.out.contains("paddock-dev"),
        "logged: {}",
        rs.out
    );
    if may_look {
        paddock_testkit::not_measured!("this user may pass over the rights of a file or folder", "run it as another user");
    }
    assert!(paddock_testkit::path::is_dir(&shut), "{}", rs.out);
    let named = format!("the old {} stays", mount.join("b").display());
    assert!(rs.out.contains(&named) && rs.out.contains("cannot be read"), "{}", rs.out);
}

#[test]
fn a_lane_that_cannot_be_taken_is_in_the_summary_as_well_as_the_warning() {
    let r = Runner::new(Some(Fail::Never));
    let mount = r.root.join("mount");
    std::fs::create_dir_all(&mount).unwrap();
    // The lanes folder is a file: no slot can be made there.
    std::fs::write(mount.join("lanes"), b"not a folder").unwrap();
    let mount_text = mount.display().to_string();
    let summary = r.root.join("summary");
    let summary_text = summary.display().to_string();
    let extra = [
        ("RUNNER_OS", "Linux"),
        ("PADDOCK_SCCACHE_MOUNT", mount_text.as_str()),
        ("PADDOCK_CI_SLOT", ""),
        ("GITHUB_STEP_SUMMARY", summary_text.as_str()),
    ];
    let rs = r.rust(&LOCAL, &extra);
    assert_eq!(rs.code, 0, "{}", rs.out);
    assert!(rs.out.contains("::warning::no lane of"), "{}", rs.out);
    assert!(
        std::fs::read_to_string(&summary).unwrap().contains("sccache lane: NOT taken"),
        "the summary says it too"
    );
    assert!(rs.env.contains("/temp/sccache\n"), "{}", rs.env);
}

#[test]
fn redis_is_used_when_asked_for_or_when_auto_has_an_endpoint() {
    let r = Runner::new(Some(Fail::Never));
    let auto = Input {
        backend: "auto",
        endpoint: "redis://h:6379",
        db: "",
        tauri: false,
    };
    let rs = same(&r, &auto, &[]);
    assert!(
        rs.env.contains("SCCACHE_REDIS_ENDPOINT=redis://h:6379\nSCCACHE_REDIS_DB=5\n"),
        "{}",
        rs.env
    );
    assert!(!rs.env.contains("SCCACHE_DIR"), "{}", rs.env);
    let redis = Input {
        backend: "redis",
        endpoint: "redis://:pw@h:6379",
        db: "7",
        tauri: false,
    };
    let rs = same(&r, &redis, &[("RUNNER_OS", "Linux")]);
    assert!(rs.env.contains("SCCACHE_REDIS_DB=7\n"), "{}", rs.env);
    assert!(!rs.out.contains(":pw@"), "the password is never printed: {}", rs.out);
    same(&r, &Input { endpoint: "", ..auto }, &[]);
}

#[test]
fn a_server_that_does_not_start_or_answer_is_tried_twice_then_the_job_is_plainly_uncached_and_says_why() {
    for (shim, cause) in [("--start-server", "start-failed-twice"), ("--show-adv-stats", "answer-not-known")] {
        let r = Runner::new(Some(Fail::On(shim)));
        let rs = same(&r, &LOCAL, &[]);
        // No wrapper, no port, no conf: only the state, so the stats step reads "not measured", never the default port's numbers (ER-33, ER-51).
        assert_eq!(
            (rs.code, rs.env.as_str()),
            (0, format!("PADDOCK_SCCACHE_STATE=off:{cause}\n").as_str()),
            "{shim}"
        );
        assert!(rs.out.contains("::warning::the sccache server did not start"), "{}", rs.out);
        assert_eq!(rs.calls.matches("--start-server").count(), 2, "one retry, no more: {}", rs.calls);
        assert!(rs.out.contains(cause), "the cause is in the log: {}", rs.out);
    }
}

/// `--start-server` ended well and its server is gone: the client then ends with 0 too, and prints counters of 0. That is no answer.
#[test]
fn a_server_that_is_gone_after_its_start_leaves_the_job_plainly_uncached() {
    let r = Runner::new(Some(Fail::Gone));
    let rs = r.rust(&LOCAL, &[]);
    assert_eq!(
        (rs.code, rs.env.as_str()),
        (0, "PADDOCK_SCCACHE_STATE=off:no-answer-after-start\n"),
        "{}",
        rs.out
    );
    assert!(rs.out.contains("nobody answers"), "{}", rs.out);
}

#[test]
fn a_server_that_starts_gets_a_start_timeout_above_the_guards_stall_in_its_conf_and_the_jobs_env() {
    let r = Runner::new(Some(Fail::Never));
    let rs = same(&r, &LOCAL, &[]);
    {
        let res = &rs;
        let conf = res
            .env
            .lines()
            .find_map(|l| l.strip_prefix("SCCACHE_CONF="))
            .unwrap_or_else(|| panic!("SCCACHE_CONF is in the job's env: {}", res.env));
        let text = std::fs::read_to_string(conf).unwrap_or_else(|e| panic!("the conf {conf}: {e}"));
        assert_eq!(text.trim(), "server_startup_timeout_ms = 30000", "{conf}");
        assert!(res.env.contains("SCCACHE_SERVER_UDS="), "the job's own socket: {}", res.env);
        assert!(!res.env.contains("PADDOCK_SCCACHE_STATE"), "{}", res.env);
    }
    // The server's own start sees the conf too (the client's wait is read there, from the file named by SCCACHE_CONF).
    let start = rs.calls.lines().find(|l| l.starts_with("--start-server")).unwrap();
    assert!(!start.trim_end().ends_with("conf="), "the start call has SCCACHE_CONF: {start}");
}

/// The server of a job outlives the step that starts it, with the store or without: it does not stop while its job may run, and it
/// has none of the marks by which a step or a test ends what it started. It has the runner's: by that the runner ends it with its job.
#[test]
fn a_server_without_the_store_stays_for_its_job_and_carries_the_runners_mark_alone() {
    let r = Runner::new(Some(Fail::Never));
    let marks = [
        ("PADDOCK_SCOPE_1_2_3", "1"),
        ("PADDOCK_REAPER_ID", "mark"),
        (paddock_env::lifeline::VAR, "1"),
        ("RUNNER_TRACKING_ID", "mark"),
    ];
    let redis = Input {
        backend: "redis",
        endpoint: "redis://192.0.2.10:6379",
        db: "",
        tauri: false,
    };
    for input in [&LOCAL, &redis] {
        let rs = r.rust(input, &marks);
        let start = rs.calls.lines().find(|l| l.starts_with("--start-server")).unwrap();
        assert!(start.contains(" idle=12600 "), "{start}");
        assert!(
            rs.env.contains("SCCACHE_IDLE_TIMEOUT=12600\n"),
            "a later step's own start neither: {}",
            rs.env
        );
        let had = std::fs::read_to_string(r.root.join("server-env")).unwrap();
        assert!(
            had.contains("SCCACHE_IDLE_TIMEOUT"),
            "positive control: the server's variables were written down: {had}"
        );
        for (mark, _) in &marks[..3] {
            assert!(!had.contains(mark), "{mark} reached the server: {had}");
        }
        let mark = had.lines().any(|l| l.contains("RUNNER_TRACKING_ID") && l.contains("mark"));
        assert!(mark, "the runner finds the server at the end of its job: {had}");
    }
    // Where no runner is, none is named.
    r.rust(&LOCAL, &[]);
    let had = std::fs::read_to_string(r.root.join("server-env")).unwrap();
    assert!(had.contains("SCCACHE_IDLE_TIMEOUT") && !had.contains("RUNNER_TRACKING_ID"), "{had}");
}

#[test]
fn wrong_inputs_fail_the_step_with_the_shells_message() {
    let r = Runner::new(Some(Fail::Never));
    let rs = same(
        &r,
        &Input {
            backend: "disk",
            endpoint: "",
            db: "",
            tauri: false,
        },
        &[],
    );
    assert_eq!(rs.code, 1);
    assert!(
        rs.out
            .contains("::error::sccache-backend must be auto, redis, local or s3 (got 'disk')"),
        "{}",
        rs.out
    );
    let rs = same(
        &r,
        &Input {
            backend: "redis",
            endpoint: "",
            db: "",
            tauri: false,
        },
        &[],
    );
    assert!(
        rs.out
            .contains("::error::sccache-backend is redis but sccache-redis-endpoint is empty"),
        "{}",
        rs.out
    );
}

#[test]
fn without_sccache_the_job_builds_without_the_cache() {
    // The shell's download cannot be pointed away from GitHub, so only its sccache step runs here; the Rust download goes to
    // a folder that has no release and fails, which is a warning.
    let r = Runner::new(None);
    let rs = same(&r, &LOCAL, &[]);
    assert_eq!((rs.code, rs.env.as_str(), rs.path.as_str()), (0, "", ""));
    // The runner class of these cases is macOS: on an arm64 host it has a pin and the download fails; on another host there is
    // no pin. Both are a warning, in the shell and here.
    assert!(
        rs.out.contains("::warning::could not download sccache 0.22.0")
            || rs.out.contains("::warning::no pinned sccache release for macOS"),
        "{}",
        rs.out
    );
    assert!(rs.out.contains("::warning::sccache is not available on this runner"), "{}", rs.out);
}

/// The runner OS of this host, as the job sees it, and whether the action pins an sccache release for it, read from the pin table
/// itself (`pin_for`, ER-42). The pairing is the real one: `RUNNER_OS` is macOS only on a Mac, where `uname -m` says `arm64` (the
/// shell's key) and Rust says `aarch64`. Faking macOS on a Linux aarch64 host made a pairing no runner has (the shell keys on
/// `macOS-aarch64`, which it does not list), and the two sides differed there only (found in the native arm64 Linux container,
/// 2026-11-14).
fn host_runner() -> (&'static str, bool) {
    let os = match std::env::consts::OS {
        "macos" => "macOS",
        "linux" => "Linux",
        _ => "Windows",
    };
    (os, paddock_dev::ci_setup_rust::pin_for(os, std::env::consts::ARCH).is_some())
}

#[test]
fn the_host_runner_pairs_the_os_with_its_own_architecture() {
    let (os, pinned) = host_runner();
    assert_eq!(os == "macOS", cfg!(target_os = "macos"));
    assert_eq!(os == "Linux", cfg!(target_os = "linux"));
    if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        assert!(pinned, "Linux arm64 has a pinned release (aarch64-unknown-linux-musl)");
    }
}

/// The explicit no-pin parity case, on a real runner pairing: Windows on arm64 has no release in the table, so on an arm64 host
/// both sides warn before the tool cache and put nothing on PATH. On an x86_64 host Windows has a pin, so the case
/// does not exist there and neither does the test; the macOS runner, an arm64 host, runs it.
#[cfg(not(target_arch = "x86_64"))]
#[test]
fn a_runner_without_a_pinned_release_is_the_same_warning_in_both() {
    let r = Runner::new(None);
    let win = [("RUNNER_OS", "Windows"), ("PADDOCK_CI_ASSUME_WINDOWS", "1")];
    let rs = r.rust(&LOCAL, &win);
    assert_eq!((rs.code, rs.path.as_str()), (0, ""), "nothing is put on PATH: {}", rs.out);
    assert!(rs.out.contains("::warning::no pinned sccache release for Windows"), "{}", rs.out);
}

#[test]
fn a_pinned_copy_in_the_tool_cache_is_put_on_path_and_used() {
    let r = Runner::new(None);
    let pinned = r.root.join("tools/sccache/0.22.0");
    std::fs::create_dir_all(&pinned).unwrap();
    write_shim(&pinned.join("sccache"), &r.calls, Fail::Never);
    let (os, has_pin) = host_runner();
    let host = [("RUNNER_OS", os)];
    let rs = r.rust(&LOCAL, &host);
    assert_eq!(rs.code, 0, "{}", rs.out);
    assert!(rs.env.contains("RUSTC_WRAPPER=sccache\n"), "{}", rs.env);
    if !has_pin {
        // No release for this host's architecture: the command warns before the tool cache, and uses the pinned copy all the same.
        assert_eq!(rs.path, "");
        return;
    }
    assert_eq!(rs.path, format!("{}\n", pinned.display()));
    // The command asks the cached copy for its version before trusting it (the shell it replaced trusted any executable file there),
    // then starts the server and asks for statistics.
    let (first, rest) = rs.calls.split_once('\n').unwrap();
    assert!(first.starts_with("--version "), "{}", rs.calls);
    assert!(rest.contains("--start-server ") && rest.contains("--show-adv-stats "), "{rest}");
    // The recorded answer is a host runner's (a slot folder of its own); a Linux container has a lane or none, with the machine's own
    // cores and memory, so it records nothing (the first Linux run of the trial 11904 showed it).
    if os == "macOS" {
        record(&r, &rs);
    }
}

#[test]
fn a_download_with_the_wrong_checksum_fails_the_step() {
    // Rust only (see above): a release folder that holds garbage under the pinned name.
    let r = Runner::new(None);
    let target = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "aarch64-apple-darwin",
        ("linux", "x86_64") => "x86_64-unknown-linux-musl",
        ("linux", "aarch64") => "aarch64-unknown-linux-musl",
        _ => return,
    };
    let os = if cfg!(target_os = "macos") { "macOS" } else { "Linux" };
    let rel = r.root.join("no-releases/v0.22.0");
    std::fs::create_dir_all(&rel).unwrap();
    std::fs::write(rel.join(format!("sccache-v0.22.0-{target}.tar.gz")), b"not an archive").unwrap();
    let rs = r.rust(&LOCAL, &[("RUNNER_OS", os)]);
    assert_eq!(rs.code, 1, "{}", rs.out);
    assert!(
        rs.out.contains(&format!("::error::sccache 0.22.0 checksum mismatch for {target}")),
        "{}",
        rs.out
    );
    assert!(rs.out.contains("Next step:"), "{}", rs.out);
    assert_eq!(rs.path, "", "nothing is put on PATH");
    assert!(!r.root.join("tools/sccache/0.22.0/sccache").try_exists().unwrap());
}

#[test]
fn the_tauri_libraries_are_installed_through_sudo_as_the_shell_did() {
    let r = Runner::new(Some(Fail::Never));
    let tauri = Input { tauri: true, ..LOCAL };
    let rs = same(&r, &tauri, &[("RUNNER_OS", "Linux")]);
    assert!(rs.calls.contains("sudo apt-get update\napt-get update\n"), "{}", rs.calls);
    assert!(
        rs.calls
            .contains("apt-get install -y libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libayatana-appindicator3-dev patchelf cmake\n"),
        "{}",
        rs.calls
    );
    // Not on another OS (the action's step condition, the command's own check).
    let rs = r.rust(&tauri, &[]);
    assert!(!rs.calls.contains("apt-get"), "{}", rs.calls);
}

#[test]
fn a_token_of_the_job_never_reaches_sccache() {
    let r = Runner::new(Some(Fail::Never));
    let rs = same(&r, &LOCAL, &[]);
    assert!(!rs.tokens.is_empty() && !rs.tokens.contains("tok-secret"), "{}", rs.tokens);
}

/// Windows host runners, Rust only (the shell's Windows branch needs cygpath): the program names, the slot's port and folder.
#[test]
fn on_a_windows_host_the_slot_and_the_exe_names_are_used() {
    let r = Runner::new(None);
    write_shim(&r.bin.join("sccache.exe"), &r.calls, Fail::Never);
    let win = [("RUNNER_OS", "Windows"), ("PADDOCK_CI_ASSUME_WINDOWS", "1")];
    let rs = r.rust(&LOCAL, &win);
    assert_eq!(rs.code, 0, "{}", rs.out);
    assert!(
        rs.env.contains("RUSTC_WRAPPER=sccache\n") && !rs.env.contains("SCCACHE_SERVER_UDS"),
        "sccache has no unix sockets on Windows: {}",
        rs.env
    );
    let port = server_port(&rs.env);
    assert!(
        rs.env.contains("/.paddock-ci/sccache-s1\n") && rs.env.contains("SCCACHE_CACHE_SIZE=10G\n"),
        "{}",
        rs.env
    );
    // sccache 0.19 expands cargo's @argfile and starts rustc with the whole command line (run 8027, os error 206).
    assert!(rs.env.contains("__CARGO_TEMPORARY_BUILD_DIR_NEW_LAYOUT_OPT_OUT=1\n"), "{}", rs.env);
    assert!(rs.calls.contains(&format!("--start-server port={port} ")), "{}", rs.calls);
    assert_eq!(rs.path, "", "a runner with the pinned version keeps it");
    let rs = r.rust(
        &LOCAL,
        &[
            ("RUNNER_OS", "Windows"),
            ("PADDOCK_CI_ASSUME_WINDOWS", "1"),
            ("PADDOCK_CI_SLOT", "s3"),
        ],
    );
    assert!(
        rs.env.contains("SCCACHE_SERVER_PORT=") && rs.env.contains("sccache-s3\n"),
        "{}",
        rs.env
    );
}

#[test]
fn on_a_windows_host_a_pinned_copy_in_the_tool_cache_is_used() {
    let r = Runner::new(None);
    let pinned = r.root.join("tools/sccache/0.22.0");
    std::fs::create_dir_all(&pinned).unwrap();
    write_shim(&pinned.join("sccache.exe"), &r.calls, Fail::Never);
    let rs = r.rust(&LOCAL, &[("RUNNER_OS", "Windows"), ("PADDOCK_CI_ASSUME_WINDOWS", "1")]);
    assert_eq!(rs.code, 0, "{}", rs.out);
    assert!(
        rs.env.contains("RUSTC_WRAPPER=sccache\n"),
        "the pinned sccache.exe is found: {}",
        rs.env
    );
    if std::env::consts::ARCH == "x86_64" {
        assert_eq!(rs.path, format!("{}\n", pinned.display()));
    } else {
        // No Windows release for this architecture: a warning, and PATH is left alone.
        assert!(rs.out.contains("::warning::no pinned sccache release for Windows"), "{}", rs.out);
    }
}

/// The Linux runner class has a pin on arm64 and x86_64 hosts alike, so this case writes `$GITHUB_PATH` wherever it runs.
#[test]
fn in_a_container_a_pinned_copy_in_the_tool_cache_is_put_on_path() {
    let r = Runner::new(None);
    let pinned = r.root.join("tools/sccache/0.22.0");
    std::fs::create_dir_all(&pinned).unwrap();
    write_shim(&pinned.join("sccache"), &r.calls, Fail::Never);
    let mount = r.root.join("mount");
    std::fs::create_dir_all(&mount).unwrap();
    let linux = [("RUNNER_OS", "Linux"), ("PADDOCK_SCCACHE_MOUNT", mount.to_str().unwrap())];
    let rs = r.rust(&LOCAL, &linux);
    assert_eq!(rs.code, 0, "{}", rs.out);
    assert_eq!(rs.path, format!("{}\n", pinned.display()));
    let (first, rest) = rs.calls.split_once('\n').unwrap();
    assert!(
        first.starts_with("--version "),
        "the port checks the cached copy's version first: {}",
        rs.calls
    );
    assert!(rest.contains("--start-server ") && rest.contains("--show-adv-stats "), "{rest}");
    record(&r, &rs);
}

const S3_INPUT: Input = Input {
    backend: "s3",
    endpoint: "",
    db: "",
    tauri: false,
};

const S3_ENV: [(&str, &str); 4] = [
    ("PADDOCK_SCCACHE_S3_BUCKET", "sccache-paddock"),
    ("PADDOCK_SCCACHE_S3_ENDPOINT", "http://192.0.2.10:15000"),
    ("PADDOCK_SCCACHE_S3_ACCESS_KEY_ID", "test-key-id"),
    ("PADDOCK_SCCACHE_S3_SECRET_ACCESS_KEY", "test-secret"),
];

/// A `curl` that answers the S3 health check as `status` says (0: healthy) and logs its arguments.
fn health_curl(r: &Runner, status: i32) {
    let calls = r.calls.display().to_string();
    StandIn::new(&r.bin, "curl")
        .answers(Actions::new().appends_with(&calls, "curl {args}\n").exit(status))
        .install()
        .unwrap();
}

/// ADR 0111: no writable folder is shared between concurrent lanes. The S3 level's local disk is a sibling of the lane's folder
/// (`<mount>/sccache-<lane>-s3`, named by `lane_sccache_dir`), never inside it (sccache's LRU evicts any file below its folder) and
/// never the same folder for two lanes (`/sccache/s3` was shared by all 6 lanes).
#[test]
fn a_container_jobs_s3_tier_is_a_sibling_of_its_lane_folder_and_never_shared_between_lanes() {
    let r = Runner::new(Some(Fail::Never));
    health_curl(&r, 0);
    let mount = r.root.join("mount");
    std::fs::create_dir_all(&mount).unwrap();
    let mount = mount.display().to_string();
    let mut tiers = Vec::new();
    for lane in ["s4", "s5"] {
        let mut env: Vec<(&str, &str)> = S3_ENV.to_vec();
        env.extend([
            ("RUNNER_OS", "Linux"),
            ("PADDOCK_SCCACHE_MOUNT", mount.as_str()),
            ("PADDOCK_CI_SLOT", lane),
        ]);
        let rs = r.rust(&S3_INPUT, &env);
        assert_eq!(rs.code, 0, "{}", rs.out);
        let dir = rs
            .env
            .lines()
            .find_map(|l| l.strip_prefix("SCCACHE_DIR="))
            .expect("SCCACHE_DIR in the job env")
            .to_string();
        let lane_dir = paddock_dev::ci_setup_rust::lane_sccache_dir(&mount, lane);
        assert_eq!(dir, format!("{lane_dir}-s3"), "{}", rs.env);
        assert!(
            !dir.starts_with(&format!("{lane_dir}/")) && dir != mount && !dir.starts_with(&format!("{mount}/s3")),
            "the S3 tier is inside the LRU-evicted lane folder or shared: {dir}"
        );
        assert!(paddock_testkit::path::is_dir(Path::new(&dir)), "{dir} was made");
        r.stop_guard(&rs.env);
        tiers.push(dir);
    }
    assert_ne!(tiers[0], tiers[1], "two lanes must not share a writable folder");
}

/// The store takes the probe and refuses to delete it: then the log names what stays, and doesn't call it removed.
#[test]
fn a_probe_that_the_store_does_not_delete_is_named() {
    let r = Runner::new(Some(Fail::Never));
    let put = r.root.join("put");
    let probe = || Case::new().args_start_with(&["-q", "-K", "-"]);
    let refused = "<Error><Code>AccessDenied</Code><Message>no delete</Message></Error>";
    StandIn::new(&r.bin, "curl")
        .when(
            &probe().file_missing(&put),
            Actions::new().writes(&put, "").stdout("").stdout("200"),
        )
        .when(&probe().file_exists(&put), Actions::new().stdout(refused).stdout("403"))
        .answers(Actions::new())
        .install()
        .unwrap();
    let rs = r.rust(&S3_INPUT, &S3_ENV);
    assert_eq!(rs.code, 0, "{}", rs.out);
    let line = rs
        .out
        .lines()
        .find(|l| l.contains("S3 write probe ok"))
        .expect("the probe was made");
    for said in [
        "may stay in the store as http://192.0.2.10:15000/sccache-paddock/",
        "answered 403 to its removal",
        "no delete",
    ] {
        assert!(line.contains(said), "{said} in {line}");
    }
    assert!(!line.contains("put and removed"), "{line}");
}

/// The chain, the bucket and the keys are the server's alone. A server a later rustc starts (ours ended) gets `$GITHUB_ENV`, which
/// holds the local disk only: with the chain and no keys it failed the build after 10 s (review of 534918839, exit 2 in 2 of 2 runs).
#[test]
fn the_s3_chain_and_keys_reach_the_servers_start_and_nothing_a_later_step_sees() {
    let r = Runner::new(Some(Fail::Never));
    health_curl(&r, 0);
    let rs = r.rust(&S3_INPUT, &S3_ENV);
    assert_eq!(rs.code, 0, "{}", rs.out);
    let start = rs
        .calls
        .lines()
        .find(|l| l.starts_with("--start-server"))
        .expect("the server is started");
    for want in [
        "chain=disk,s3",
        "bucket=sccache-paddock",
        "idle=12600",
        "meta=true",
        "key=test-key-id",
        "secret=test-secret",
        "errlog=",
    ] {
        assert!(start.contains(want), "the server's start lacks `{want}`: {start}");
    }
    assert!(
        !start.ends_with("errlog="),
        "the server writes its errors to the job's temp folder: {start}"
    );
    for gone in [
        "MULTILEVEL",
        "SCCACHE_BUCKET",
        "SCCACHE_ENDPOINT",
        "AWS_ACCESS",
        "AWS_SECRET",
        "test-secret",
        "test-key-id",
    ] {
        assert!(!rs.env.contains(gone), "$GITHUB_ENV holds `{gone}`:\n{}", rs.env);
    }
    for want in [
        "SCCACHE_IDLE_TIMEOUT=12600\n",
        "AWS_EC2_METADATA_DISABLED=true\n",
        "SCCACHE_DIR=",
        "SCCACHE_ERROR_LOG=",
    ] {
        assert!(rs.env.contains(want), "$GITHUB_ENV lacks `{want}`:\n{}", rs.env);
    }
    assert!(
        rs.calls.contains("curl ") && rs.calls.contains("/minio/health/live"),
        "the health check is an HTTP request: {}",
        rs.calls
    );
    // sccache talks to the timeout guard on 127.0.0.1, never to the store itself (user decision 2026-11-20).
    assert!(
        start.contains("endpoint=127.0.0.1:") && !start.contains("192.0.2.10") && start.contains("ssl=false"),
        "{start}"
    );
    // The S3 level's local disk is a folder of its own: what S3 backfills never reaches the plain folder a release build reads.
    assert!(
        start.contains("dir=") && start.contains("-s3 "),
        "the server's L0 is the sibling s3 folder: {start}"
    );
    assert!(
        rs.env.lines().any(|l| l.starts_with("SCCACHE_DIR=") && l.ends_with("-s3")),
        "a server a later rustc starts uses it too: {}",
        rs.env
    );
    assert!(
        !rs.env.lines().any(|l| l.starts_with("SCCACHE_DIR=") && !l.ends_with("-s3")),
        "no plain folder in the job env: {}",
        rs.env
    );
    r.stop_guard(&rs.env);
    assert!(!rs.out.contains("test-secret") && !rs.out.contains("test-key-id"), "{}", rs.out);
}

/// A release or tag run holds no key in practice; with one it still stays on the plain local disk and never starts the S3 level.
#[test]
fn a_tag_run_with_a_key_stays_on_the_plain_local_disk() {
    let r = Runner::new(Some(Fail::Never));
    health_curl(&r, 0);
    let mut env = S3_ENV.to_vec();
    env.push(("GITHUB_REF", "refs/tags/dyno-v1.2.0"));
    let rs = r.rust(&S3_INPUT, &env);
    assert_eq!(rs.code, 0, "{}", rs.out);
    assert!(
        rs.out.contains("a release or tag build never reads the shared S3 cache"),
        "{}",
        rs.out
    );
    assert!(!rs.env.contains("PADDOCK_S3_GUARD_PORT") && !rs.env.contains("-s3\n"), "{}", rs.env);
    let start = rs
        .calls
        .lines()
        .find(|l| l.starts_with("--start-server"))
        .expect("the server is started");
    assert!(start.contains("chain= ") && start.contains("key= "), "no chain and no key: {start}");
}

/// No `--sccache-backend` at all: the default is s3, so a job that passes its key uses the local disk first and the store behind it.
#[test]
fn the_default_backend_is_s3() {
    let r = Runner::new(Some(Fail::Never));
    health_curl(&r, 0);
    let rs = r.rust(&Input { backend: "", ..S3_INPUT }, &S3_ENV);
    assert_eq!(rs.code, 0, "{}", rs.out);
    let start = rs
        .calls
        .lines()
        .find(|l| l.starts_with("--start-server"))
        .expect("the server is started");
    assert!(
        start.contains("chain=disk,s3") && start.contains("bucket=sccache-paddock"),
        "the default is the S3 chain: {start}"
    );
    r.stop_guard(&rs.env);
}

/// The default with no secret passed: the local disk, one notice naming the cause (never a failure).
#[test]
fn the_default_without_a_secret_falls_back_to_the_disk_with_a_notice() {
    let r = Runner::new(Some(Fail::Never));
    let env: Vec<(&str, &str)> = S3_ENV
        .iter()
        .copied()
        .filter(|(k, _)| !k.contains("KEY") && !k.contains("SECRET"))
        .collect();
    let rs = r.rust(&Input { backend: "", ..S3_INPUT }, &env);
    assert_eq!(rs.code, 0, "{}", rs.out);
    assert!(rs.out.contains("::notice::sccache: this workflow passes no S3 key"), "{}", rs.out);
    assert!(!rs.env.contains("MULTILEVEL") && rs.env.contains("SCCACHE_DIR="), "{}", rs.env);
}

/// A release or tag run with the default backend: the local disk, whatever key it holds.
#[test]
fn the_default_on_a_tag_or_release_run_is_the_plain_local_disk() {
    for extra in [("GITHUB_REF", "refs/tags/dyno-v1.2.0"), ("PADDOCK_DEV_DOWNLOAD", "0")] {
        let r = Runner::new(Some(Fail::Never));
        health_curl(&r, 0);
        let mut env = S3_ENV.to_vec();
        env.push(extra);
        let rs = r.rust(&Input { backend: "", ..S3_INPUT }, &env);
        assert_eq!(rs.code, 0, "{}", rs.out);
        assert!(
            rs.out.contains("a release or tag build never reads the shared S3 cache"),
            "{extra:?}: {}",
            rs.out
        );
        let start = rs
            .calls
            .lines()
            .find(|l| l.starts_with("--start-server"))
            .expect("the server is started");
        assert!(
            start.contains("chain= ") && start.contains("key= "),
            "{extra:?}: no chain and no key: {start}"
        );
        assert!(!rs.env.contains("PADDOCK_S3_GUARD_PORT"), "{}", rs.env);
    }
}

/// A store whose health check fails is not used: the job warns and runs on its local disk (never fails the build).
#[test]
fn a_store_that_fails_its_health_check_leaves_the_job_on_its_local_disk() {
    let r = Runner::new(Some(Fail::Never));
    health_curl(&r, 22);
    let rs = r.rust(&S3_INPUT, &S3_ENV);
    assert_eq!(rs.code, 0, "{}", rs.out);
    assert!(rs.out.contains("::warning::sccache: the S3 health check"), "{}", rs.out);
    let start = rs
        .calls
        .lines()
        .find(|l| l.starts_with("--start-server"))
        .expect("the server is started");
    assert!(start.contains("chain= ") && start.contains("key= "), "no chain and no key: {start}");
    assert!(
        rs.env.contains("RUSTC_WRAPPER=sccache\n") && !rs.env.contains("MULTILEVEL"),
        "{}",
        rs.env
    );
}

/// The port of the job's own sccache server (Windows), from `$GITHUB_ENV`: a number the operating system chose, never a fixed one.
fn server_port(env: &str) -> u16 {
    env.lines()
        .find_map(|l| l.strip_prefix("SCCACHE_SERVER_PORT="))
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| panic!("the job env names the server's port:\n{env}"))
}

/// The port of the timeout guard that setup-rust started, from `$GITHUB_ENV`.
fn guard_port(env: &str) -> u16 {
    named_guard_port(env).unwrap_or_else(|| panic!("the job env names the guard's port:\n{env}"))
}

fn named_guard_port(env: &str) -> Option<u16> {
    let port = env.lines().find_map(|l| l.strip_prefix("PADDOCK_S3_GUARD_PORT="))?;
    Some(port.parse().unwrap())
}

/// What `ci sccache-stats` sends: the guard ends.
fn send_stop(port: u16) -> std::io::Result<()> {
    use std::io::Write;
    let mut c = std::net::TcpStream::connect(("127.0.0.1", port))?;
    c.write_all(b"PADDOCK-STALL-GUARD-STOP\n")
}

/// The guard setup-rust starts outlives the step, forwards nothing a later step could see a key in, and the job's log and env name it.
#[test]
fn the_s3_guard_is_started_for_the_job_and_named_in_its_env() {
    let r = Runner::new(Some(Fail::Never));
    health_curl(&r, 0);
    let rs = r.rust(&S3_INPUT, &S3_ENV);
    assert_eq!(rs.code, 0, "{}", rs.out);
    assert!(rs.env.contains("PADDOCK_S3_GUARD_LOG="), "{}", rs.env);
    assert!(rs.out.contains("through the timeout guard on 127.0.0.1:"), "{}", rs.out);
    // It is alive after the step ended: a connection is accepted (and then ends the guard).
    r.stop_guard(&rs.env);
}

/// A test that fails, or never stops its guard, leaves none on the machine: it ends with the runner.
#[test]
fn a_guard_that_a_test_does_not_stop_ends_with_its_runner() {
    let r = Runner::new(Some(Fail::Never));
    health_curl(&r, 0);
    let port = guard_port(&r.rust(&S3_INPUT, &S3_ENV).env);
    let listens = || std::net::TcpStream::connect(("127.0.0.1", port)).is_ok();
    assert!(listens());
    drop(r);
    paddock_testkit::wait::wait_until("the guard ends", || !listens());
}

/// A store behind TLS cannot be guarded (the stream is opaque and the certificate would not match 127.0.0.1): the job stays on its disk.
#[test]
fn an_https_store_is_not_used_because_the_guard_cannot_sit_in_front_of_it() {
    let r = Runner::new(Some(Fail::Never));
    health_curl(&r, 0);
    let https = [
        ("PADDOCK_SCCACHE_S3_BUCKET", "sccache-paddock"),
        ("PADDOCK_SCCACHE_S3_ENDPOINT", "https://192.0.2.10:15000"),
        ("PADDOCK_SCCACHE_S3_ACCESS_KEY_ID", "test-key-id"),
        ("PADDOCK_SCCACHE_S3_SECRET_ACCESS_KEY", "test-secret"),
    ];
    let rs = r.rust(&S3_INPUT, &https);
    assert_eq!(rs.code, 0, "{}", rs.out);
    assert!(
        rs.out.contains("::warning::sccache: the timeout guard") && rs.out.contains("https"),
        "{}",
        rs.out
    );
    assert!(
        !rs.env.contains("PADDOCK_S3_GUARD_PORT") && !rs.env.contains("MULTILEVEL"),
        "{}",
        rs.env
    );
}

/// `ci s3-guard serve` by itself: one `PORT <n>` line, forwards, and ends on the stop request.
#[test]
fn the_guard_command_announces_its_port_and_ends_on_the_stop_request() {
    use std::io::BufRead;
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("guard.log");
    // Ended when this test fails: by itself it would go on for hours.
    let mut child: paddock_testkit::TestChild = crate::dev_bin::command()
        .args(["ci", "s3-guard", "serve", "--upstream", "127.0.0.1:9", "--log"])
        .arg(&log)
        .current_dir(repo())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    std::io::BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let port: u16 = line
        .trim()
        .strip_prefix("PORT ")
        .expect("the first line is PORT <n>")
        .parse()
        .unwrap();
    send_stop(port).expect("the guard listens");
    let status = child.wait().unwrap();
    assert!(status.success(), "{status:?}");
}

/// No script sits between cargo and rustc (run 6365: a `rustc-wrapper.cmd` broke every Windows build, `cmd.exe`'s command line is 8191
/// characters at most): the wrapper is sccache itself, whatever build folder the job names. (Moved from a JS test of the shell step.)
#[test]
fn the_wrapper_is_sccache_itself_whatever_build_folder_the_job_has() {
    for extra in [
        vec![],
        vec![("CARGO_TARGET_DIR", "/work/abc/.paddock-ci-target")],
        vec![("CARGO_BUILD_TARGET_DIR", "/x")],
    ] {
        let r = Runner::new(Some(Fail::Never));
        let rs = r.rust(&LOCAL, &extra);
        assert_eq!(rs.code, 0, "{extra:?}: {}", rs.out);
        assert!(rs.env.lines().any(|l| l == "RUSTC_WRAPPER=sccache"), "{extra:?}: {}", rs.env);
    }
}

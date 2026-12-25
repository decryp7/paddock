//! Takes each guard of the disk clean-up out, one at a time, and names the tests that then fail (roadmap 1116). It lives on a
//! `measure/` branch, which nothing can land, and runs only in the Linux CI container, started with `./dev ci run-test`:
//!
//! - The changed copies exist only in [`SCRATCH`], in the container's own file system, which goes with the job.
//! - The changed programs run as a user of their own ([`UID`] and up) who can write only in `run-<n>/` beside their copy. Before the first guard
//!   goes, [`fence`] looks for anything that user could write in every mounted folder, the checkout and cargo's folders: one find ends
//!   it all as not measured. So the system keeps what jobs share safe, not the code under test.
//! - The copies are built without sccache, into a folder of their own.
//! - Each test program is a process of its own and ends after 60 s by `timeout`.
//!
//! One start of this test works for [`SLICE`] and writes down what it has; `--stress-count` starts it again until the list is done.

// windows-twin: none: taking guards out is allowed in a copy on the Linux CI machine only
#![cfg(target_os = "linux")]

use paddock_testkit::TestCommand;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const SCRATCH: &str = "/var/tmp/disk-guards";
const UID: usize = 60_001;
const WORKERS: usize = 3;
/// The `ci` profile stops a test after 15 minutes.
const SLICE: Duration = Duration::from_secs(10 * 60);
const AREAS: [&str; 6] = ["disk::", "safe_remove", "worktree::", "kept_folders", "env_health", "removal_rules"];

struct Worker {
    dir: PathBuf,
    uid: usize,
    turn: usize,
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

fn must(what: &str, cmd: &mut TestCommand) -> String {
    let o = cmd.output().unwrap_or_else(|e| panic!("NOT MEASURED: {what}: {e}"));
    assert!(o.status.success(), "NOT MEASURED: {what}: {}", text(&o));
    text(&o)
}

fn env(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

impl Worker {
    fn repo(&self) -> PathBuf {
        self.dir.join("repo")
    }

    fn run(&self) -> PathBuf {
        self.dir.join(format!("run-{}", self.turn))
    }

    /// `program` as this worker's user, with nothing of the job's environment but where the tools are.
    fn as_user(&self, program: &str) -> TestCommand {
        let id = self.uid.to_string();
        let mut c = TestCommand::new("setpriv");
        c.args(["--reuid", &id, "--regid", &id, "--clear-groups", "--no-new-privs", program]);
        c.env_clear().current_dir(self.repo().join("tools/paddock-dev"));
        for name in ["PATH", "RUSTUP_HOME", "CARGO_HOME", "RUSTUP_TOOLCHAIN"] {
            if let Some(v) = env(name) {
                c.env(name, v);
            }
        }
        let run = self.run();
        c.env("HOME", run.join("home"))
            .env("TMPDIR", run.join("tmp"))
            .env("PADDOCK_DEV_TARGETS", run.join("dev-targets"))
            .env("PADDOCK_WORKTREE_ROOT", run.join("dev-targets/wt"))
            .env("CI", "true")
            // As nextest starts them: a process for each test.
            .env("NEXTEST", "1")
            .env("NEXTEST_EXECUTION_MODE", "process-per-test")
            .env("LANG", "C.UTF-8");
        c
    }

    /// The next `run-<n>/`, the only place its user can write. An old one stays: what a stopped test left running has nothing else.
    fn fresh(&mut self) {
        self.turn = (self.turn..).find(|n| !self.dir.join(format!("run-{n}")).exists()).unwrap();
        for d in ["home", "tmp", "dev-targets/wt"] {
            std::fs::create_dir_all(self.run().join(d)).unwrap();
        }
        let id = self.uid.to_string();
        must(
            "chown of run/",
            TestCommand::new("chown").args(["-R", &format!("{id}:{id}")]).arg(self.run()),
        );
    }

    /// The copy of the checked-out files: owned by root, so the changed programs can only read it.
    fn copy(&self, checkout: &Path) {
        let repo = self.repo();
        std::fs::create_dir_all(&repo).unwrap();
        let sh = "git ls-files -z | tar --null -T - -cf - | tar -xf - -C \"$1\"";
        must(
            "the copy",
            TestCommand::new("bash")
                .args(["-euo", "pipefail", "-c", sh, "copy"])
                .arg(&repo)
                .current_dir(checkout),
        );
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["add", "-A"],
            &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "copy"],
        ] {
            must("git in the copy", TestCommand::new("git").args(args).current_dir(&repo));
        }
    }

    /// Builds the two test programs and gives their paths; `Err` is the compiler's first error.
    fn build(&self) -> Result<Vec<PathBuf>, String> {
        let target = format!("build.target-dir='{}'", self.dir.join("target").display());
        let o = TestCommand::new("cargo")
            .args(["test", "--no-run", "--offline", "--locked", "--lib", "--test", "it"])
            .args(["--message-format", "json", "--config", &target, "--config", "profile.dev.debug=0"])
            .env("RUSTC_WRAPPER", "")
            .env("CARGO_BUILD_RUSTC_WRAPPER", "")
            .env("CARGO_INCREMENTAL", "1")
            .env_remove("NEXTEST")
            .current_dir(self.repo().join("tools/paddock-dev"))
            .output()
            .map_err(|e| e.to_string())?;
        let out = String::from_utf8_lossy(&o.stdout).into_owned();
        let lines: Vec<Value> = out.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        if !o.status.success() {
            let first = lines
                .iter()
                .find(|v| v["message"]["level"] == "error")
                .and_then(|v| v["message"]["rendered"].as_str().map(str::to_string));
            return Err(first.unwrap_or_else(|| String::from_utf8_lossy(&o.stderr).into_owned()));
        }
        let bins: Vec<PathBuf> = lines
            .iter()
            .filter(|v| v["profile"]["test"] == true && v["target"]["name"] != "build-script-build")
            .filter_map(|v| v["executable"].as_str().map(PathBuf::from))
            .collect();
        if bins.len() == 2 {
            Ok(bins)
        } else {
            Err(format!("two test programs were expected: {bins:?}"))
        }
    }

    /// The tests of [`AREAS`], each with its program.
    fn tests(&self, bins: &[PathBuf]) -> Vec<(PathBuf, String)> {
        let mut all = Vec::new();
        for b in bins {
            let list = must(
                "the list of tests",
                self.as_user(b.to_str().unwrap()).args(["--list", "--format", "terse"]),
            );
            for name in list.lines().filter_map(|l| l.strip_suffix(": test")) {
                if AREAS.iter().any(|a| name.contains(a)) && !name.contains("build_") {
                    all.push((b.clone(), name.to_string()));
                }
            }
        }
        all
    }

    /// Why `name` failed, or `None`.
    fn one(&self, (bin, name): &(PathBuf, String)) -> Option<String> {
        let o = self
            .as_user("timeout")
            .args(["--kill-after=5", "60"])
            .arg(bin)
            .args(["--exact", name])
            .output()
            .unwrap();
        if o.status.success() {
            return None;
        }
        if o.status.code() == Some(124) {
            return Some("ended after 60 s".into());
        }
        let said = text(&o);
        let at = said
            .lines()
            .skip_while(|l| !l.contains("panicked at"))
            .take(3)
            .collect::<Vec<_>>()
            .join(" ");
        Some(at.chars().take(240).collect())
    }

    /// The tests that fail, twice in a row.
    fn red(&self, tests: &[(PathBuf, String)]) -> Vec<(String, String)> {
        let queue = Mutex::new(tests.iter().collect::<VecDeque<_>>());
        let red = Mutex::new(Vec::new());
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get() / WORKERS).max(2);
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    loop {
                        let Some(t) = queue.lock().unwrap().pop_front() else { return };
                        if self.one(t).is_some()
                            && let Some(why) = self.one(t)
                        {
                            red.lock().unwrap().push((t.1.clone(), why));
                        }
                    }
                });
            }
        });
        let mut red = red.into_inner().unwrap();
        red.sort();
        red
    }
}

/// Everything outside the container's own file system, and what the job itself uses there, must be out of the user's reach.
fn fence(w: &Worker, checkout: &Path) {
    let scratch = Path::new(SCRATCH);
    for p in [w.repo(), w.run().join("home"), w.run().join("tmp"), w.run().join("dev-targets/wt")] {
        let real = p.canonicalize().unwrap();
        assert!(real.starts_with(scratch), "NOT MEASURED: {} is {}", p.display(), real.display());
    }
    let system = ["proc", "sysfs", "cgroup", "cgroup2", "devpts", "mqueue", "devtmpfs"];
    let mut own = false;
    let mut look: Vec<PathBuf> = vec![checkout.to_path_buf()];
    for line in std::fs::read_to_string("/proc/self/mountinfo").unwrap().lines() {
        let (left, right) = line.split_once(" - ").unwrap();
        let (at, kind) = (left.split(' ').nth(4).unwrap(), right.split(' ').next().unwrap());
        println!("fence: mount {at} ({kind})");
        assert!(
            !scratch.starts_with(at) || at == "/",
            "NOT MEASURED: {SCRATCH} lies in the mount {at}"
        );
        own |= at == "/" && kind == "overlay";
        let memory = kind == "tmpfs" && (at == "/dev" || at == "/dev/shm" || at.starts_with("/proc") || at.starts_with("/sys"));
        if at != "/" && !memory && !system.contains(&kind) {
            look.push(at.into());
        }
    }
    assert!(own, "NOT MEASURED: the root is no container's own file system");
    for name in [
        "CARGO_HOME",
        "RUSTUP_HOME",
        "RUNNER_TOOL_CACHE",
        "RUNNER_TEMP",
        "HOME",
        "GITHUB_WORKSPACE",
        "SCCACHE_DIR",
    ] {
        look.extend(env(name).filter(|p| p.exists()));
    }
    look.extend(
        ["/var/run/docker.sock", "/root", "/opt", "/usr", "/home"]
            .map(PathBuf::from)
            .into_iter()
            .filter(|p| p.exists()),
    );
    for p in look {
        // `-writable` asks the system as this user. What it may not even list, it cannot change either.
        let o = w
            .as_user("timeout")
            .args(["300", "find"])
            .arg(&p)
            .args(["!", "-type", "l", "-writable", "!", "-path", "/dev/*", "-print", "-quit"])
            .output()
            .unwrap();
        assert_ne!(
            o.status.code(),
            Some(124),
            "NOT MEASURED: {} was not searched to its end",
            p.display()
        );
        let found = String::from_utf8_lossy(&o.stdout).trim().to_string();
        assert!(found.is_empty(), "NOT MEASURED: the changed programs could write {found}");
        println!("fence: nothing to write in {}", p.display());
    }
    // The control: the same question does find what it can write.
    let o = w
        .as_user("find")
        .arg(w.run())
        .args(["-writable", "-print", "-quit"])
        .output()
        .unwrap();
    assert!(!o.stdout.is_empty(), "NOT MEASURED: the search finds nothing at all");
}

fn wanted(rule: &str) -> Vec<String> {
    let parts = rule.split("test(").skip(1);
    parts
        .filter_map(|p| p.split(')').next())
        .map(|p| p.trim_start_matches('=').to_string())
        .collect()
}

#[test]
fn each_guard_taken_out_turns_a_test_red() {
    if ["/etc/paddock-ci-release", "/.dockerenv"]
        .iter()
        .any(|p| !std::fs::exists(p).unwrap_or(false))
    {
        paddock_testkit::not_measured!("this runs only in the Linux CI container; next step: ./dev ci run-test --os linux");
    }
    let started = Instant::now();
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().to_path_buf();
    let results = Path::new(SCRATCH).join("results");
    let guards: Vec<Value> = serde_json::from_str(include_str!("disk_guards.json")).unwrap();
    let todo: Vec<usize> = (0..guards.len()).filter(|i| !results.join(format!("{i}.json")).exists()).collect();
    if todo.is_empty() {
        println!("all {} guards are measured", guards.len());
        return;
    }
    let first = !results.exists();
    let queue = Mutex::new(todo.into_iter().collect::<VecDeque<_>>());
    std::thread::scope(|s| {
        for k in 0..WORKERS {
            let (queue, guards, results, checkout) = (&queue, &guards, &results, &checkout);
            s.spawn(move || {
                let mut w = Worker {
                    dir: Path::new(SCRATCH).join(format!("w{k}")),
                    uid: UID + k,
                    turn: 0,
                };
                let ready = w.dir.join("ready.json");
                if !ready.exists() {
                    if !w.dir.join("copied").exists() {
                        w.copy(checkout);
                        std::fs::write(w.dir.join("copied"), "").unwrap();
                    }
                    w.fresh();
                    fence(&w, checkout);
                    let bins = w
                        .build()
                        .unwrap_or_else(|e| panic!("NOT MEASURED: the unchanged copy does not build: {e}"));
                    let tests = w.tests(&bins);
                    // Unchanged. What fails here can't say anything later: it is left out by name.
                    let red: Vec<String> = w
                        .red(&tests)
                        .into_iter()
                        .map(|(n, why)| {
                            println!("worker {k}: left out, red without a change: {n}: {why}");
                            n
                        })
                        .collect();
                    println!(
                        "worker {k}: unchanged: {} tests, {} red; ready after {:?}",
                        tests.len(),
                        red.len(),
                        started.elapsed()
                    );
                    assert!(
                        tests.len() > 200 && red.len() * 10 < tests.len(),
                        "NOT MEASURED: the unchanged copy is not green"
                    );
                    std::fs::write(&ready, json!(red).to_string()).unwrap();
                }
                // A start that was stopped may have left a guard out of the copy.
                must(
                    "the copy as it was",
                    TestCommand::new("git").args(["checkout", "-q", "--", "."]).current_dir(w.repo()),
                );
                let left_out: Vec<String> = serde_json::from_str(&std::fs::read_to_string(&ready).unwrap()).unwrap();
                while started.elapsed() < SLICE {
                    let Some(i) = queue.lock().unwrap().pop_front() else { return };
                    let g = &guards[i];
                    let s = |k: &str| g[k].as_str().unwrap().to_string();
                    let file = w.repo().join(s("file"));
                    let whole = std::fs::read_to_string(&file).unwrap();
                    assert_eq!(whole.matches(&s("text")).count(), 1, "NOT MEASURED: {}", s("guard"));
                    std::fs::write(&file, whole.replacen(&s("text"), &s("without"), 1)).unwrap();
                    w.fresh();
                    let (said, red) = match w.build() {
                        Err(e) => (
                            format!("does not compile: {}", e.lines().take(6).collect::<Vec<_>>().join(" ")),
                            Vec::new(),
                        ),
                        Ok(bins) => {
                            let all: Vec<_> = w.tests(&bins).into_iter().filter(|(_, n)| !left_out.contains(n)).collect();
                            let wanted = wanted(&s("tests"));
                            let (near, far): (Vec<_>, Vec<_>) = all.into_iter().partition(|(_, n)| wanted.iter().any(|p| n.contains(p)));
                            let mut red = w.red(&near);
                            let mut ran = near.len();
                            if red.is_empty() {
                                red = w.red(&far);
                                ran += far.len();
                            }
                            (format!("{} red of {ran}", red.len()), red)
                        }
                    };
                    std::fs::write(&file, whole).unwrap();
                    let line = json!({"n": i, "guard": s("guard"), "result": said, "red": red});
                    println!("GUARD {line}");
                    std::fs::create_dir_all(results).unwrap();
                    std::fs::write(results.join(format!("{i}.json")), line.to_string()).unwrap();
                }
            });
        }
    });
    let done = std::fs::read_dir(&results).map_or(0, Iterator::count);
    println!(
        "{done} of {} guards measured{}",
        guards.len(),
        if first { " (first start)" } else { "" }
    );
}

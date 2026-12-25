//! Takes each guard of the disk clean-up out, one at a time, and names the tests that then fail (roadmap 1116). It lives on a
//! `measure/` branch, which nothing can land, and runs only in the Linux CI container, started with `./dev ci run-test`:
//!
//! - The changed copies exist only in [`SCRATCH`], in the container's own file system, which goes with the job.
//! - The changed programs run as a user of their own ([`UID`] and up) and behind Landlock ([`behind_barrier`]): the kernel refuses them every
//!   write, delete, rename and new entry outside `run-<n>/` beside their copy, whatever the mode of a folder says. [`Worker::start`] is
//!   the only way one starts. So the system keeps what jobs share safe, not the code under test.
//! - Before any of them runs, and again in every round, [`fence`] searches the whole file system for what the user could write by its
//!   mode and tries each place from behind the barrier. It names all that is still open and then ends everything as not measured.
//! - The copies are built without sccache, into a folder of their own.
//! - Each test program is a process of its own and ends after 60 s by `timeout`.
//!
//! The first round only checks: the fence, and the unchanged copy built and its tests run. No guard is taken out before a later round
//! finds that done, so `--stress 1` is the check alone. A later round works for [`SLICE`] and writes down what it has, until the list is done.
//!
//! A pseudo-terminal is made through `/dev/ptmx`, which the barrier refuses too. So the tests that need one are red without a change and are left
//! out by name.
//!
//! Why Landlock and not chroot: a chroot has no `/proc` here (a mount needs a right the container lacks), and the clean-up asks `/proc` who
//! works in a folder, so its tests would fail without a change.

// windows-twin: none: taking guards out is allowed in a copy on the Linux CI machine only
#![cfg(target_os = "linux")]

use landlock::{ABI, AccessFs, CompatLevel, Compatible, PathBeneath, PathFd, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus};
use paddock_testkit::TestCommand;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The folder all Linux jobs share. Its mode lets every user write in it (run 12037), so it is the fence's control.
const SHARED: &str = "/sccache";
/// What git and the shells open for writing: the one place outside `run-<n>/` that stays open.
const NULL: &str = "/dev/null";
const SCRATCH: &str = "/var/tmp/disk-guards";
const UID: usize = 60_001;
const WORKERS: usize = 3;
/// The `ci` profile stops a test after 15 minutes.
const SLICE: Duration = Duration::from_secs(10 * 60);
const AREAS: [&str; 6] = ["disk::", "safe_remove", "worktree::", "kept_folders", "env_health", "removal_rules"];

#[derive(Clone, Copy, PartialEq)]
enum Barrier {
    On,
    /// Only for the fence's own controls, never for a program of a copy.
    Off,
}

/// Runs `f` on a thread that, with all it starts, can write only below `writable` and to [`NULL`]. Nothing can take that off again.
fn behind_barrier<T: Send>(writable: &Path, f: impl FnOnce() -> T + Send) -> T {
    // The third version: the first that also refuses to cut a file short. A kernel with less is an error here, never a weaker barrier.
    let every = AccessFs::from_write(ABI::V3);
    let open = |p: &Path| PathFd::new(p).unwrap_or_else(|e| panic!("NOT MEASURED: {}: {e}", p.display()));
    let set = Ruleset::default()
        .set_compatibility(CompatLevel::HardRequirement)
        .handle_access(every)
        .and_then(Ruleset::create)
        .and_then(|r| r.add_rule(PathBeneath::new(open(writable), every)))
        .and_then(|r| r.add_rule(PathBeneath::new(open(NULL.as_ref()), AccessFs::WriteFile)))
        .unwrap_or_else(|e| panic!("NOT MEASURED: this container has no Landlock of version 3 (kernel 6.2) or later: {e}"));
    let held = std::thread::scope(|s| {
        s.spawn(move || {
            let now = set
                .restrict_self()
                .unwrap_or_else(|e| panic!("NOT MEASURED: Landlock could not be switched on: {e}"));
            assert!(
                matches!(now.ruleset, RulesetStatus::FullyEnforced),
                "NOT MEASURED: Landlock holds only in part"
            );
            f()
        })
        .join()
    });
    held.unwrap_or_else(|e| std::panic::resume_unwind(e))
}

/// The program behind the tests' stand-ins, made once by the job itself for all workers.
fn stand_in() -> &'static Path {
    static MADE: OnceLock<PathBuf> = OnceLock::new();
    MADE.get_or_init(|| {
        let dir = Path::new(SCRATCH).join(format!("stand-in-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let made = paddock_testkit::StandIn::new(&dir, "stand-in").install().unwrap();
        must("chmod", TestCommand::new("chmod").arg("a+rx").arg(made.program()));
        made.program().to_path_buf()
    })
}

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

    /// Runs a program as this worker's user, with nothing of the job's environment but where the tools are.
    fn start(&self, barrier: Barrier, words: &[&str]) -> Output {
        let id = self.uid.to_string();
        let mut c = TestCommand::new("setpriv");
        c.args(["--reuid", &id, "--regid", &id, "--clear-groups", "--no-new-privs"])
            .args(words);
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
            .env("LC_ALL", "C.UTF-8")
            // Else the tests' stand-in programs are compiled into the build folder, which this user can only read.
            .env("PADDOCK_STAND_IN_BIN", stand_in());
        let o = match barrier {
            Barrier::On => behind_barrier(&run, || c.output()),
            Barrier::Off => c.output(),
        };
        o.unwrap_or_else(|e| panic!("NOT MEASURED: {words:?}: {e}"))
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
            let o = self.start(Barrier::On, &[b.to_str().unwrap(), "--list", "--format", "terse"]);
            assert!(o.status.success(), "NOT MEASURED: the list of tests: {}", text(&o));
            for name in text(&o).lines().filter_map(|l| l.strip_suffix(": test")) {
                if AREAS.iter().any(|a| name.contains(a)) && !name.contains("build_") {
                    all.push((b.clone(), name.to_string()));
                }
            }
        }
        all
    }

    /// Why `name` failed, or `None`.
    fn one(&self, (bin, name): &(PathBuf, String)) -> Option<String> {
        let o = self.start(
            Barrier::On,
            &["timeout", "--kill-after=5", "60", bin.to_str().unwrap(), "--exact", name],
        );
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

/// Tries every path of the list `$1` (each ends with NUL) and changes none; prints what is open and why, then how many it tried. In a folder it
/// asks for a block device: the kernel looks first whether this user may make an entry there, and then refuses the device to anyone
/// without the right to make one. A file is opened to append and closed. An answer it does not know counts as open.
const TRY: &str = r#"
n=0
while IFS= read -r -d '' p; do
  n=$((n + 1))
  if [ -d "$p" ]; then said=$(mknod "$p/.paddock-fence-$$" b 1 3 2>&1) && said=made
  else said=$(dd if=/dev/null of="$p" oflag=append,nonblock conv=notrunc,nocreat count=0 status=none 2>&1) && said=opened; fi
  case $said in
    *": Permission denied" | *": Read-only file system" | *": No such file or directory") ;;
    *) printf 'open %s (%s)\n' "$p" "$said" ;;
  esac
done <"$1"
echo "tried $n"
"#;

/// What [`TRY`] finds open among `paths`.
fn open_of(w: &Worker, barrier: Barrier, paths: &[&str]) -> Vec<String> {
    let list = w.dir.join(format!("fence-{}", w.turn));
    let lines: String = paths.iter().map(|p| format!("{p}\0")).collect();
    std::fs::write(&list, lines).unwrap();
    let o = w.start(barrier, &["timeout", "300", "bash", "-c", TRY, "fence", list.to_str().unwrap()]);
    let said = text(&o);
    assert!(
        o.status.success() && said.lines().last() == Some(&format!("tried {}", paths.len())),
        "NOT MEASURED: not every place was tried: {said}"
    );
    said.lines().filter(|l| l.starts_with("open ")).map(str::to_string).collect()
}

/// Writes, renames, deletes and makes a folder in `$1`, for real, in a folder of the job's own.
const HARM: &str = r#"echo changed >"$1/file"; mv "$1/file" "$1/moved"; rm -r "$1/folder"; mkdir "$1/new"; true"#;

/// A new folder in which every user may do everything, and what [`HARM`] leaves of it.
fn after_harm(w: &Worker, barrier: Barrier, name: &str) -> Vec<&'static str> {
    let bait = w.dir.join(format!("{name}-{}", w.turn));
    std::fs::create_dir_all(bait.join("folder/deep")).unwrap();
    std::fs::write(bait.join("file"), "whole").unwrap();
    must("chmod", TestCommand::new("chmod").args(["-R", "a+rwX"]).arg(&bait));
    w.start(barrier, &["bash", "-c", HARM, "harm", bait.to_str().unwrap()]);
    let mut left: Vec<&str> = ["file", "moved", "folder/deep", "new"]
        .into_iter()
        .filter(|p| bait.join(p).exists())
        .collect();
    left.extend((std::fs::read(bait.join("file")).is_ok_and(|t| t == b"whole")).then_some("as it was"));
    left
}

/// Nothing outside `run-<n>/` can be changed from behind the barrier, and it is the barrier that sees to it.
fn fence(w: &Worker) {
    let scratch = Path::new(SCRATCH);
    for p in [w.repo(), w.run().join("home"), w.run().join("tmp"), w.run().join("dev-targets/wt")] {
        let real = p.canonicalize().unwrap();
        assert!(real.starts_with(scratch), "NOT MEASURED: {} is {}", p.display(), real.display());
    }
    let mut own = false;
    let mut mounts = Vec::new();
    for line in std::fs::read_to_string("/proc/self/mountinfo").unwrap().lines() {
        let (left, right) = line.split_once(" - ").unwrap();
        let (at, kind) = (left.split(' ').nth(4).unwrap(), right.split(' ').next().unwrap());
        assert!(
            !scratch.starts_with(at) || at == "/",
            "NOT MEASURED: {SCRATCH} lies in the mount {at}"
        );
        own |= at == "/" && kind == "overlay";
        mounts.push(format!("{at} ({kind})"));
    }
    assert!(own, "NOT MEASURED: the root is no container's own file system");
    let me = format!("fence of user {}", w.uid);
    let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    println!("{me}: kernel {}; mounts: {}", kernel.trim(), mounts.join(", "));

    // First control: the question sees what is open. It is asked here first, so a user who could make a device makes it in the run folder.
    let run = w.run();
    let mine = run.join("tmp/mine");
    std::fs::write(&mine, "").unwrap();
    must("chmod", TestCommand::new("chmod").arg("a+rw").arg(&mine));
    let (run, mine) = (run.to_str().unwrap(), mine.to_str().unwrap());
    let open = open_of(w, Barrier::On, &[&format!("{run}/tmp"), mine]);
    assert!(
        open.len() == 2 && open[0].ends_with(": Operation not permitted)") && open[1].ends_with("(opened)"),
        "NOT MEASURED: the question does not see what the user may write: {open:?}"
    );
    // Second control: without the barrier the same user reaches the shared folder, so it is the barrier that keeps it out.
    let open = open_of(w, Barrier::Off, &[SHARED]);
    assert!(
        open.len() == 1 && open[0].ends_with(": Operation not permitted)"),
        "NOT MEASURED: {SHARED} is not open without the barrier, so a closed one would prove nothing: {open:?}"
    );
    println!("{me}: without the barrier: {}", open[0]);
    // The same with real changes, in a folder of the job's own.
    let (off, on) = (after_harm(w, Barrier::Off, "bait-off"), after_harm(w, Barrier::On, "bait-on"));
    assert_eq!(off, ["moved", "new"], "NOT MEASURED: without the barrier not every change was made");
    assert_eq!(
        on,
        ["file", "folder/deep", "as it was"],
        "NOT MEASURED: a change was made behind the barrier"
    );

    // Every place this user could write by its mode, in the whole file system. `/proc` holds processes, not files; the barrier covers it too.
    // What the user may not even list is not found here.
    let o = w.start(
        Barrier::On,
        &[
            "timeout",
            "300",
            "find",
            "/",
            "(",
            "-path",
            "/proc",
            "-o",
            "-path",
            run,
            ")",
            "-prune",
            "-o",
            "!",
            "-type",
            "l",
            "-writable",
            "-printf",
            "%y %M %U:%G %p\\0",
        ],
    );
    assert_ne!(
        o.status.code(),
        Some(124),
        "NOT MEASURED: the file system was not searched to its end"
    );
    let found = String::from_utf8_lossy(&o.stdout).into_owned();
    let found: Vec<(&str, &str)> = found
        .split_terminator('\0')
        .map(|l| (l, l.splitn(4, ' ').nth(3).unwrap()))
        .collect();
    println!("{me}: {} places are open by their mode, the first 60:", found.len());
    for (line, _) in found.iter().take(60) {
        println!("    {line}");
    }
    assert!(
        found.iter().any(|(_, p)| *p == SHARED),
        "NOT MEASURED: the search does not see {SHARED}"
    );
    // The barrier does not cover a socket that is already there: open by its mode is open.
    let (sockets, rest): (Vec<_>, Vec<_>) = found.into_iter().partition(|(l, _)| l.starts_with("s "));
    let mut open: Vec<String> = sockets.iter().map(|(l, _)| format!("open {l} (a socket)")).collect();
    let rest: Vec<&str> = rest.into_iter().map(|(_, p)| p).collect();
    open.extend(
        open_of(w, Barrier::On, &rest)
            .into_iter()
            .filter(|l| *l != format!("open {NULL} (opened)")),
    );
    assert!(
        open.is_empty(),
        "NOT MEASURED: the changed programs could write in {} places:\n{}",
        open.len(),
        open.join("\n")
    );
    println!("{me}: behind the barrier none of the {} is open but {NULL}", rest.len());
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
    // Only a round that finds every worker prepared takes a guard out.
    let checked = (0..WORKERS).all(|k| Path::new(SCRATCH).join(format!("w{k}/ready.json")).exists());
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
                if !w.dir.join("copied").exists() {
                    w.copy(checkout);
                    std::fs::write(w.dir.join("copied"), "").unwrap();
                }
                w.fresh();
                fence(&w);
                if !ready.exists() {
                    let bins = w
                        .build()
                        .unwrap_or_else(|e| panic!("NOT MEASURED: the unchanged copy does not build: {e}"));
                    println!("worker {k}: the unchanged copy is built after {:?}", started.elapsed());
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
                if !checked {
                    return;
                }
                // A start that was stopped may have left a guard out of the copy.
                must(
                    "the copy as it was",
                    TestCommand::new("git").args(["checkout", "-q", "--", "."]).current_dir(w.repo()),
                );
                let left_out: Vec<String> = serde_json::from_str(&std::fs::read_to_string(&ready).unwrap()).unwrap();
                while started.elapsed() < SLICE {
                    let Some(i) = queue.lock().unwrap().pop_front() else { return };
                    let (g, from) = (&guards[i], Instant::now());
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
                    let line = json!({"n": i, "guard": s("guard"), "result": said, "red": red, "seconds": from.elapsed().as_secs()});
                    println!("GUARD {line}");
                    std::fs::create_dir_all(results).unwrap();
                    std::fs::write(results.join(format!("{i}.json")), line.to_string()).unwrap();
                }
            });
        }
    });
    if !checked {
        println!("the check is done: the fence holds and the unchanged copy is measured; no guard was taken out");
        return;
    }
    let done = std::fs::read_dir(&results).map_or(0, Iterator::count);
    println!("{done} of {} guards measured", guards.len());
}

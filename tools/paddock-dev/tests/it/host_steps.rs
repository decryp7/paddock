//! The host steps of `dev ci` against the shell they replace (docs/plans/ci-in-rust.md, WP-4): `stable-workspace`, `node-caches`,
//! `host-tools`, `sccache-stats`, `build-folder`, `prune-folder`, `prune-build-folder` and `host-cleanup` run once as the shell does
//! (`conformance/ci/host/*.sh`, `build-folder.sh`, `tools/prune-*.sh`, `tools/host-cleanup.sh`, under the runner's `bash -e -o
//! pipefail`) and once as the Rust command, each on its own copy of the same fixture folder, and must agree on everything that
//! reaches the job: the exit code, standard output, `$GITHUB_ENV`, `$GITHUB_PATH`, the calls of the wrapped programs and the state of
//! the folders afterwards. Spellings that differ on purpose are normalised before the comparison: durations, the scratch folder, the
//! `run:`/`ran:` lines of the wrapper contract, `ci isolation`'s own messages (standard error in the script) and the `Next step:` the Rust errors add to the shell's cause (ER-27). Every case
//! runs under a scratch folder (ER-14: never the machine's CI home, temp folders or processes). Unix only: Windows jobs run the real
//! thing, and `host_steps_golden.rs` keeps the answers as literals for every OS.
// windows-twin: host_steps_golden.rs
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_testkit::{Actions, Case, Exec, StandIn, TestCommand};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

fn repo() -> PathBuf {
    paddock_env::winpath::real(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// One fixture: a scratch folder with the runner's folders in it.
struct Fx {
    dir: tempfile::TempDir,
}

impl Fx {
    fn root(&self) -> PathBuf {
        paddock_env::winpath::real(self.dir.path()).unwrap()
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.root().join(rel)
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.p(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    /// A stand-in program at `rel` (its folder is made); install it when its answers are set.
    fn stand_in(&self, rel: &str) -> StandIn {
        let p = self.p(rel);
        let dir = p.parent().unwrap();
        std::fs::create_dir_all(dir).unwrap();
        StandIn::new(dir, p.file_name().unwrap().to_str().unwrap())
    }

    /// A program on the front of PATH that records its call (arguments, and what it saw of the job's token) in `calls`; `answer` adds
    /// what it prints and its exit code to that first step.
    fn shim(&self, name: &str, answer: impl FnOnce(Actions) -> Actions) {
        let log = Actions::new().appends_with(&self.p("calls").display().to_string(), "{name} {args} token={env:GITHUB_TOKEN}\n");
        self.stand_in(&format!("bin/{name}")).answers(answer(log)).install().unwrap();
    }

    fn big(&self, rel: &str, kb: usize) {
        let data: Vec<u8> = (0..kb * 1024).map(|i| (i.wrapping_mul(2_654_435_761usize) >> 7) as u8).collect();
        self.write(
            &format!("{rel}/blob"),
            &String::from_utf8_lossy(&data.iter().map(|b| b % 26 + b'a').collect::<Vec<u8>>()),
        );
    }
}

fn fixture() -> Fx {
    // The scratch folder is `$TMPDIR` (a folder of the agent's own when the tests run under an agent), never the machine's own.
    let fx = Fx {
        dir: tempfile::Builder::new().prefix("paddock-hs-").tempdir().unwrap(),
    };
    std::fs::create_dir_all(fx.p("home")).unwrap();
    std::fs::create_dir_all(fx.p("bin")).unwrap();
    std::fs::create_dir_all(fx.p("work/abc/hostexecutor")).unwrap();
    fx.write("work/abc/hostexecutor/Cargo.toml", "x");
    fx
}

/// Files up to this many bytes are compared as text by [`tree`], bigger ones by length.
const TEXT_LIMIT: u64 = 4096;

/// What a run leaves: the exit code, the normalised output and the files the job reads, and the folders' state.
#[derive(Debug, PartialEq, Eq)]
struct Seen {
    code: i32,
    stdout: String,
    github_env: String,
    github_path: String,
    calls: String,
    tree: Vec<String>,
}

/// The text with the fixture's folder, durations and the spellings that differ on purpose normalised.
fn norm(text: &str, fx: &Fx) -> String {
    let root = fx.root().display().to_string();
    let dur = regex::Regex::new(r" in \d+ s\b").unwrap();
    let private = regex::Regex::new(r"<ROOT>/tmp/(tmp\.[A-Za-z0-9]+|guardian-as-user\.[0-9]+\.[0-9]+)").unwrap();
    let secs_cell = regex::Regex::new(r"\| \d+ s \|").unwrap();
    // The guardian's failure line: `(exit 3, 1 s)`.
    let secs_paren = regex::Regex::new(r", \d+ s\)").unwrap();
    let sizes = regex::Regex::new(r"(is|still) \d+( \(cap|;)").unwrap();
    let bash_killed = regex::Regex::new(r": line \d+: +\d+ Killed ").unwrap();
    // A hung git ends at its limit (the Rust git's own, outside a clock mark) or, with a clock mark, when the abandoned phase ends it
    // (`signal 9`: the git's limit is then the general one, so a slow start cannot meet the phase's limit).
    let timed_out_last =
        regex::Regex::new(r"Last output: kept-clone: git [a-z-]+ failed \((?:timed out after \d+ s|signal 9)\)\.").unwrap();
    let timed_out_why = regex::Regex::new(r"\(kept-clone: git [a-z-]+ failed \((?:timed out after \d+ s|signal 9)\)\)").unwrap();
    let timed_out_line = regex::Regex::new(r"^kept-clone: git [a-z-]+ failed \((?:timed out after \d+ s|signal 9)\)$").unwrap();
    // The Rust phase says how many programs of an abandoned phase it ended and how long that took (ER-27); the shell's `bounded` ends
    // the function's tree and says nothing.
    let ended_line = regex::Regex::new(r": ended \d+ program\(s\) of the abandoned phase in \d+ ms$").unwrap();
    // The host's load at the job's end is a reading of the moment: the two runs cannot see the same one (ER-27).
    // The Rust command reads every OS; the shell twin reads /proc and sysctl only: the figures and the words of a reading that one of them
    // could not take are masked, the line itself stays.
    let reading = regex::Regex::new(r"(host at the (?:start|end) of the job): [^\n]*").unwrap();
    let text = reading.replace_all(text, "$1: READING").into_owned();
    text.replace(&root, "<ROOT>")
        .lines()
        // The wrapper contract's lines, and the one line per pattern the Rust clean-up adds (ER-27).
        // The shim's `kit:` lines name the implementation it chose; they are not the step's output.
        .filter(|l| {
            !l.starts_with("run: ")
                && !l.starts_with("ran: ")
                && !l.starts_with("host-cleanup: pattern ")
                && !l.starts_with("kit: ")
                // bash's own note about the phase it killed at its limit (a job-control message, not the step's): macOS bash 3.2
                // says `Killed: 9`, Linux bash 5 `<script>: line N: <pid> Killed  <command>`.
                && !l.contains(" Killed: 9 ")
                && !bash_killed.is_match(l)
                // The Rust phase's error output names the git it ended at its limit; the shell's is empty (it killed the process).
                && !timed_out_line.is_match(l)
                && !ended_line.is_match(l)
        })
        .map(|l| {
            let l = dur.replace_all(l, " in N s").to_string();
            // The guardian step's private folder: `mktemp -d` in the shell, `guardian-as-user.<pid>.<n>` in Rust.
            let l = private.replace_all(&l, "<PRIVATE>").to_string();
            let l = secs_cell.replace_all(&l, "| N s |").to_string();
            let l = secs_paren.replace_all(&l, ", N s)").to_string();
            // The shell says `cargo test --no-run failed`, the Rust command quotes the command (backticks) and names how it ended.
            let l = l.replace(
                "`cargo test --no-run` failed (exit 101; output above).",
                "cargo test --no-run failed (output above)",
            );
            let l = l.replace("cargo test --no-run failed (exit 101)", "cargo test --no-run failed (output above)");
            // The shell's `bounded` prints the exit status of the phase's last command; the Rust phase has one failure, `exit 1`.
            let l = l.replace(" failed (exit 128) in N s", " failed (exit 1) in N s");
            // A git that hangs: the Rust tool names the command in the last output (the shell's was empty, it ended the process itself).
            let l = timed_out_last.replace_all(&l, "Last output: .").to_string();
            let l = timed_out_why.replace_all(&l, "()").to_string();
            // The shell's last-output text ends with a space (the `tr` of the tail's last newline); the Rust text does not.
            let l = l.replace(" ); ", "); ").replace(") )", "))");
            // `du`'s directory blocks and ours differ by a kilobyte or two: the size in a prune line is not compared.
            let l = sizes
                .replace_all(&l, "$1 N$2")
                .to_string()
                .replace(" (.gitea/actions/host-tools)", "");
            // The guardian shell ends its error with the next step as a plain sentence; the Rust line says `Next step:`, cut below.
            let l = l.replace(
                ". Run the same command in the CI image to see it",
                ". Next step: run the same command in the CI image to see it.",
            );
            match (l.starts_with("::error::"), l.find(" Next step: ")) {
                (true, Some(at)) => l[..at].to_string(),
                _ => l,
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim_end_matches('\n')
        .to_string()
}

/// Every file, folder and link below the fixture's `work`, `home`, `ws`, `mount` and `tmp` folders (the job's own files `github-*` and `calls` are
/// compared separately): `kind path` or `l path -> target`.
/// Left out: `.paddock-owner.toml`, which the Rust kit writes through dev-disk's slot paths and the shell fallback (deleted at WP-11) does not.
fn tree(fx: &Fx) -> Vec<String> {
    let mut out = Vec::new();
    let root = fx.root();
    let written = regex::Regex::new(r"(?m)^# Written by .*$").unwrap();
    let mut stack = vec![root.clone()];
    while let Some(d) = stack.pop() {
        // A folder the test made unreadable is listed as such (a step that removed it would leave no line).
        let Ok(listing) = std::fs::read_dir(&d) else {
            out.push(format!("unreadable {}", d.strip_prefix(&root).unwrap().display()));
            continue;
        };
        let mut entries: Vec<_> = listing.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let p = e.path();
            let rel = p.strip_prefix(&root).unwrap().display().to_string();
            if matches!(rel.as_str(), "bin" | "calls" | "github-env" | "github-path") || rel.starts_with("bin/") {
                continue;
            }
            // The owner record `./dev disk` reads (feat/dev-disk): the Rust kit's slot paths write it, the shell fallback does not.
            // It is not part of what a step does, so the parity of the two compares everything else.
            if e.file_name() == ".paddock-owner.toml" {
                continue;
            }
            let t = e.file_type().unwrap();
            if t.is_symlink() {
                let target = std::fs::read_link(&p)
                    .unwrap()
                    .display()
                    .to_string()
                    .replace(&root.display().to_string(), "<ROOT>");
                out.push(format!("l {rel} -> {target}"));
            } else if t.is_dir() {
                out.push(format!("d {rel}"));
                stack.push(p);
            } else {
                // The size of a file is its content: a blob compares by length, text by text.
                let len = std::fs::metadata(&p).unwrap().len();
                // Text up to TEXT_LIMIT compares as text, with the fixture's folder and the step's own name normalised; a bigger file
                // (a blob) compares by length. The limit was 400 bytes: `ci.toml` holds the fixture's folder twice and is 403 bytes
                // (shell) against 411 (Rust, a longer header) under a test temp folder of this length, so its length differed
                // by design and the test failed only for a longer `$TMPDIR` (the dev volume's, WP-1 of fseventsd-growth-2026-11-30).
                let content = if len < TEXT_LIMIT {
                    let text = std::fs::read_to_string(&p)
                        .unwrap_or_default()
                        .replace(&root.display().to_string(), "<ROOT>");
                    written.replace_all(&text, "# Written by <the step>").to_string()
                } else {
                    format!("{len} bytes")
                };
                out.push(format!("f {rel} {content:?}"));
            }
        }
    }
    out.sort();
    out
}

/// How to run one step: the shell form and the Rust form, with `<ROOT>` in any argument or variable replaced by the fixture's folder.
struct Step {
    shell: Vec<&'static str>,
    shell_env: Vec<(&'static str, String)>,
    rust: Vec<&'static str>,
    env: Vec<(&'static str, String)>,
    cwd: Option<&'static str>,
}

fn fill(s: &str, fx: &Fx) -> String {
    s.replace("<ROOT>", &fx.root().display().to_string())
}

fn base_env(fx: &Fx) -> Vec<(String, String)> {
    vec![
        ("PATH".into(), format!("{}:/usr/bin:/bin:/usr/sbin", fx.p("bin").display())),
        ("HOME".into(), fx.p("home").display().to_string()),
        ("PADDOCK_CI_TABLES".into(), repo().join("conformance/ci").display().to_string()),
        // A secret of the job that no step has any use for: the Rust command never passes it on.
        ("GITHUB_TOKEN".into(), "tok-secret".into()),
        ("GITHUB_ENV".into(), fx.p("github-env").display().to_string()),
        ("GITHUB_PATH".into(), fx.p("github-path").display().to_string()),
    ]
}

fn run_one(fx: &Fx, step: &Step, rust: bool) -> Seen {
    // Standard error joins standard output in the order written (`exec 2>&1`): `ci isolation`'s own messages go to standard error in
    // the script, and the step prints them with its own lines, so the two are compared as the job log shows them.
    let mut cmd = TestCommand::new("sh");
    cmd.args(["-c", "exec 2>&1; exec \"$@\"", "sh"]);
    if rust {
        cmd.arg(crate::dev_bin::PATH);
        cmd.arg("ci").args(step.rust.iter().map(|a| fill(a, fx)));
    } else {
        cmd.arg("bash");
        // The script's own path is the repository's; the arguments after it are the fixture's.
        let script = repo().join(step.shell[0]);
        cmd.args(["-e", "-o", "pipefail"])
            .arg(script)
            .args(step.shell[1..].iter().map(|a| fill(a, fx)));
    }
    let cwd = step.cwd.map_or_else(repo, |c| fx.p(c));
    cmd.current_dir(cwd);
    for (k, v) in base_env(fx)
        .into_iter()
        .chain(step.env.iter().map(|(k, v)| (k.to_string(), fill(v, fx))))
    {
        cmd.env(k, v);
    }
    if !rust {
        for (k, v) in &step.shell_env {
            cmd.env(k, fill(v, fx));
        }
    }
    // ADR 0103: every process the step starts ends with it. The step runs in a group of the reaper's with its token; the reaper ends
    // anything of the step still running (a hung git shim's `sleep`, a holder a phase limit left), and the test fails on a leak
    // (ER-14). The order matters: wait for the step itself, then reap, then read the pipes to their end, so a leaked process that
    // still holds a pipe cannot keep the read (and the test) waiting.
    let reaper = paddock_testkit_start::Reaper::new("a host step");
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = reaper.spawn_test(cmd).unwrap();
    let drain = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let _ = std::io::Read::read_to_end(&mut p, &mut buf);
            }
            buf
        })
    };
    let stdout = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>));
    let stderr = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>));
    let status = child.wait().unwrap();
    let left = reaper.reap();
    let out = std::process::Output {
        status,
        stdout: stdout.join().expect("the stdout reader panicked"),
        stderr: stderr.join().expect("the stderr reader panicked"),
    };
    assert!(
        left.is_empty(),
        "the {} step left processes running after it ended: {left:?}",
        if rust { "Rust" } else { "shell" }
    );
    let read = |rel: &str| std::fs::read_to_string(fx.p(rel)).unwrap_or_default();
    // The shell passes the whole environment to the programs it runs, so its shims see the job's token; the Rust command never lets
    // it through (ToolCall). The shell's side is read without it so every other difference shows, and a Rust leak shows as one.
    let calls = if rust {
        read("calls")
    } else {
        read("calls").replace("token=tok-secret", "token=")
    };
    // The raw output, before `norm`: the harness shows it only for a failing test, where a normalised line (a filtered job-control
    // note, a replaced spelling) could otherwise hide what the step really printed (ER-27).
    eprintln!(
        "---- {} raw output (exit {:?}) ----\n{}",
        if rust { "Rust" } else { "shell" },
        out.status,
        String::from_utf8_lossy(&out.stdout)
    );
    Seen {
        code: out.status.code().unwrap_or(-1),
        stdout: norm(&String::from_utf8_lossy(&out.stdout), fx),
        github_env: norm(&read("github-env"), fx),
        github_path: norm(&read("github-path"), fx),
        calls: norm(&calls, fx),
        tree: tree(fx),
    }
}

/// Runs both on a fresh fixture each (made by `setup`) and demands they agree; returns what the Rust command left.
///
/// Both fixtures are made, and their stand-ins written, here on the calling thread before either side starts a program. Written on
/// the two threads, a stand-in's copy (`StandIn::install` falls back to a copy where the stub's folder is on another file system, as in
/// the Linux container) can still have its write descriptor open when the other side forks, and the child keeps that copy until it
/// execs: the shell's own exec of the stand-in then fails with "Text file busy" (ETXTBSY), which only the test kit's spawns retry
/// (`paddock_env::text_busy`), not a script. With every write finished before the first fork there is no such window; the sides
/// still run side by side (ADR 0103), and the setup is a few small files.
fn same(setup: &(dyn Fn(&Fx) + Sync), step: &Step) -> Seen {
    let (a, b) = (fixture(), fixture());
    setup(&a);
    setup(&b);
    // A step whose shell twin is gone (`shell` empty) is run once, in Rust, against the recorded answer only.
    let rust = if step.shell.is_empty() {
        run_one(&b, step, true)
    } else {
        let (shell, rust) = paddock_testkit::both(|| run_one(&a, step, false), || run_one(&b, step, true));
        assert_eq!(shell, rust, "the shell (left) and the Rust command (right) differ");
        rust
    };
    recorded(&rust);
    rust
}

thread_local! {
    /// How many answers this test has compared with its recorded file so far: the order of the calls is the key of the next one.
    static CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The recorded answer of the Rust command (`tests/golden/host-steps/<test>.txt`, one section per call of [`same`] in the order the
/// test makes them). It is what the shell twins and the Rust side agreed on while both existed: once a twin is deleted, this file is the
/// whole of the comparison, so one changed answer turns the test red. A changed answer is a reviewed edit made with
/// `PADDOCK_GOLDEN_BLESS=1 cargo nextest run -E 'test(host_steps::)'` (refused in CI), never by hand.
fn recorded(seen: &Seen) {
    let name = std::thread::current().name().unwrap_or("unnamed").replace("::", "-");
    let n = CALLS.with(|c| {
        c.set(c.get() + 1);
        c.get()
    });
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/golden/host-steps/{name}.txt"));
    let section = format!("== call {n}\n{seen:#?}\n");
    if crate::golden::bless() {
        // Bless rewrites a test's file from its first call and appends the later ones.
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        if n == 1 {
            std::fs::write(&path, &section).unwrap();
        } else {
            let mut all = std::fs::read_to_string(&path).unwrap_or_default();
            all.push_str(&section);
            std::fs::write(&path, all).unwrap();
        }
        return;
    }
    let file = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "no recorded answer {} ({e}): record it with PADDOCK_GOLDEN_BLESS=1 cargo nextest run -E 'test(host_steps::)'",
            path.display()
        )
    });
    let want = file
        .split("== call ")
        .find(|part| part.starts_with(&format!("{n}\n")))
        .unwrap_or_else(|| panic!("{} has no call {n}", path.display()));
    assert_eq!(
        format!(
            "call {n}\n{want_body}",
            want_body = want.strip_prefix(&format!("{n}\n")).unwrap().trim_end()
        ),
        format!("call {n}\n{}", section.strip_prefix(&format!("== call {n}\n")).unwrap().trim_end()),
        "the Rust command's answer differs from {} (call {n})",
        path.display()
    );
}

#[test]
fn both_fixtures_are_set_up_on_the_calling_thread_before_either_side_runs() {
    // ETXTBSY (see `same`): a stand-in written on one side's thread while the other side forks is a program the shell cannot exec. The
    // reproduction is the cause, not the symptom: the symptom needs a fork inside the copy's window, which a test cannot place.
    let seen = std::sync::Mutex::new(Vec::new());
    same(&|_| seen.lock().unwrap().push(std::thread::current().id()), &sccache_stats(None));
    let seen = seen.into_inner().unwrap();
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert!(
        seen.iter().all(|t| *t == std::thread::current().id()),
        "setup ran on a side's own thread: {seen:?}"
    );
}

// ---- stable-workspace ----

fn stable(os: &'static str, extra: Vec<(&'static str, String)>) -> Step {
    let mut env = vec![
        ("RUNNER_OS", os.to_string()),
        ("PADDOCK_CI_SLOT", "s1".into()),
        ("GITHUB_WORKSPACE", "<ROOT>/work/abc/hostexecutor".into()),
    ];
    env.extend(extra);
    Step {
        shell: vec!["conformance/ci/host/stable-workspace.sh"],
        shell_env: vec![("NAME", "decryp7/paddock-crate".into())],
        rust: vec!["stable-workspace", "--name", "decryp7/paddock-crate"],
        env,
        cwd: Some("work/abc/hostexecutor"),
    }
}

#[test]
fn stable_workspace_moves_the_checkout_leaves_a_link_and_sets_the_workspace() {
    let seen = same(&|_| {}, &stable("macOS", vec![]));
    assert_eq!(seen.code, 0, "{seen:?}");
    assert!(
        seen.github_env
            .starts_with("PADDOCK_WORKSPACE=<ROOT>/home/.paddock-ci/src/decryp7_paddock-crate-s1"),
        "{seen:?}"
    );
    assert!(
        seen.tree
            .iter()
            .any(|l| l.starts_with("l work/abc/hostexecutor -> <ROOT>/home/.paddock-ci/src/decryp7_paddock-crate-s1")),
        "{:?}",
        seen.tree
    );
    assert!(
        seen.tree
            .iter()
            .any(|l| l.starts_with("f home/.paddock-ci/src/decryp7_paddock-crate-s1/Cargo.toml")),
        "{:?}",
        seen.tree
    );
}

#[test]
fn stable_workspace_leaves_linux_a_linked_folder_and_a_job_without_a_slot_alone() {
    same(&|_| {}, &stable("Linux", vec![]));
    let linked = same(
        &|fx| {
            std::fs::create_dir_all(fx.p("elsewhere")).unwrap();
            std::fs::remove_dir_all(fx.p("work/abc/hostexecutor")).unwrap();
            std::os::unix::fs::symlink(fx.p("elsewhere"), fx.p("work/abc/hostexecutor")).unwrap();
        },
        &stable("macOS", vec![]),
    );
    assert_eq!(linked.stdout, "stable-workspace: already linked");
    let mut noslot = stable("macOS", vec![]);
    noslot.env.retain(|(k, _)| *k != "PADDOCK_CI_SLOT");
    let seen = same(&|_| {}, &noslot);
    assert!(
        seen.stdout
            .contains("::warning::stable-workspace: no kept folder of this job's slot"),
        "{seen:?}"
    );
}

// ---- node-caches ----

fn node_caches(os: &'static str, angular: &'static str, extra: Vec<(&'static str, String)>) -> Step {
    let mut env = vec![
        ("RUNNER_OS", os.to_string()),
        ("PADDOCK_CI_SLOT", "s1".into()),
        ("GITHUB_WORKSPACE", "<ROOT>/ws".into()),
        ("RUNNER_TEMP", "<ROOT>/tmp".into()),
        // The runner's old shared mount: it exists in one case and is never written (ADR 0111).
        ("PADDOCK_CI_MOUNT", "<ROOT>/no-mount".into()),
    ];
    env.extend(extra);
    Step {
        shell: vec!["conformance/ci/host/node-caches.sh"],
        shell_env: vec![("ANGULAR_DIR", angular.into()), ("NAME", "e2e-1".into())],
        rust: if angular.is_empty() {
            vec!["node-caches", "--name", "e2e-1"]
        } else {
            vec!["node-caches", "--angular-dir", "ui", "--name", "e2e-1"]
        },
        env,
        cwd: None,
    }
}

fn with_stale_angular(fx: &Fx) {
    fx.write("ws/ui/.angular/cache/stale", "");
}

#[test]
fn node_caches_keeps_npm_and_the_angular_cache_in_the_slots_folders_on_a_host() {
    let seen = same(&with_stale_angular, &node_caches("macOS", "ui", vec![]));
    assert!(
        seen.github_env.starts_with("npm_config_cache=<ROOT>/home/.paddock-ci/npm-s1"),
        "{seen:?}"
    );
    assert!(
        seen.tree
            .contains(&"l ws/ui/.angular/cache -> <ROOT>/home/.paddock-ci/angular/e2e-1-s1".to_string()),
        "{:?}",
        seen.tree
    );
    same(&with_stale_angular, &node_caches("macOS", "", vec![]));
}

#[test]
fn node_caches_in_a_container_are_the_jobs_own_folders_and_the_mount_is_never_written() {
    let seen = same(
        &|fx| {
            with_stale_angular(fx);
            std::fs::create_dir_all(fx.p("no-mount")).unwrap();
        },
        &node_caches("Linux", "ui", vec![]),
    );
    assert!(seen.github_env.contains("npm_config_cache=<ROOT>/tmp/node-caches/npm"), "{seen:?}");
    assert!(
        seen.tree
            .contains(&"l ws/ui/.angular/cache -> <ROOT>/tmp/node-caches/angular".to_string()),
        "{:?}",
        seen.tree
    );
    assert!(
        !seen.tree.iter().any(|l| l.contains("no-mount/")),
        "nothing below the mount: {:?}",
        seen.tree
    );
}

/// A tag run (rule 78, ADR 0085 section 4): kit.sh picks the shell on a tag (`release_reason`), so both sides are held to the same
/// fresh npm folder and no kept Angular link, on every OS, starting from what a branch run left (a link to a kept folder, or a folder).
fn tag_run(os: &'static str) -> Step {
    node_caches(
        os,
        "ui",
        vec![("GITHUB_REF", "refs/tags/debrief-v1.0.0".into()), ("GITHUB_RUN_ID", "77".into())],
    )
}

fn with_kept_angular_link(fx: &Fx) {
    std::fs::create_dir_all(fx.p("kept-angular")).unwrap();
    std::fs::write(fx.p("kept-angular/entry"), "kept").unwrap();
    std::fs::create_dir_all(fx.p("ws/ui/.angular")).unwrap();
    std::os::unix::fs::symlink(fx.p("kept-angular"), fx.p("ws/ui/.angular/cache")).unwrap();
}

#[test]
fn a_tag_run_of_node_caches_reads_no_kept_cache_on_either_side_and_either_os() {
    for os in ["macOS", "Linux"] {
        for (what, setup) in [
            ("a kept link", &with_kept_angular_link as &(dyn Fn(&Fx) + Sync)),
            ("a kept folder", &with_stale_angular as &(dyn Fn(&Fx) + Sync)),
        ] {
            let seen = same(setup, &tag_run(os));
            assert_eq!(seen.code, 0, "{os} {what}: {seen:?}");
            assert!(
                seen.github_env.contains("npm_config_cache=<ROOT>/tmp/npm-cache-tag-77"),
                "{os} {what}: {seen:?}"
            );
            assert!(!seen.github_env.contains(".paddock-ci"), "{os} {what}: no slot folder: {seen:?}");
            assert!(
                !seen.tree.iter().any(|l| l.contains("ws/ui/.angular/cache")),
                "{os} {what}: the kept Angular cache is gone from the workspace: {:?}",
                seen.tree
            );
            assert!(
                !seen.tree.iter().any(|l| l.starts_with("l ")),
                "{os} {what}: nothing is linked on a tag: {:?}",
                seen.tree
            );
        }
    }
}

/// P3: on Windows a junction is a directory to git bash (`-L` is false), so the tag script asks the file system first and removes only
/// the link (`rmdir`), never `rm -rf` through it into the kept cache. The Windows tools are stand-ins here: `cygpath` and a `cmd` that
/// answers the PowerShell reparse-point question with `True` and records its calls; the "junction" is a folder holding what the kept cache holds.
#[test]
fn the_tag_script_removes_a_junction_as_a_link_and_never_walks_into_it() {
    let fx = fixture();
    fx.write("ws/ui/.angular/cache/kept-entry", "kept");
    let out = tag_script(&fx, "echo True\n");
    let calls = std::fs::read_to_string(fx.p("calls")).unwrap_or_default();
    assert!(calls.contains("ReparsePoint"), "{calls}\n{}", String::from_utf8_lossy(&out.stdout));
    assert!(calls.contains("rmdir"), "the junction is removed as a link: {calls}");
    assert!(
        fx.p("ws/ui/.angular/cache/kept-entry").is_file(),
        "nothing was removed through the junction"
    );
}

/// A host with no `.angular/cache` (a new host, a cleaned clone, the first bundle) has nothing to remove: the Rust twin does nothing there,
/// and the script must neither ask the file system nor fail (the question on a missing path is an error, not an answer).
#[test]
fn the_tag_script_does_nothing_and_succeeds_when_there_is_no_angular_cache() {
    let fx = fixture();
    fx.write("ws/ui/package.json", "{}");
    let out = tag_script(&fx, "echo 'Cannot find path'; exit 1\n");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    assert!(
        !std::fs::read_to_string(fx.p("calls")).unwrap_or_default().contains("ReparsePoint"),
        "nothing is asked about a path that is not there"
    );
}

/// The answers a real folder gets: `False` is a real folder (removed), anything else (no PowerShell, an error, another language's text) refuses
/// and removes nothing. The question is locale-free: `True` or `False`, never a message to match.
#[test]
fn the_tag_script_fails_closed_when_the_file_system_cannot_say_and_removes_a_real_folder_when_it_says_false() {
    let fx = fixture();
    fx.write("ws/ui/.angular/cache/entry", "x");
    let out = tag_script(&fx, "echo 'Access is denied.'; exit 1\n");
    assert!(!out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("cannot tell whether"),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(
        fx.p("ws/ui/.angular/cache/entry").is_file(),
        "nothing is removed when the answer is not True or False"
    );
    let fx = fixture();
    fx.write("ws/ui/.angular/cache/entry", "x");
    let out = tag_script(&fx, "echo False\n");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    assert!(!fx.p("ws/ui/.angular/cache").exists(), "a real folder is removed");
}

/// Runs the tag script from `fx`'s workspace with stand-in `cygpath`, a `cmd` that records its calls (`rmdir` succeeds) and a `powershell`
/// that records its call and answers with `answer` (a shell snippet).
fn tag_script(fx: &Fx, answer: &str) -> std::process::Output {
    use std::os::unix::fs::PermissionsExt;
    fx.write("bin/cygpath", "#!/bin/sh\nfor a; do last=\"$a\"; done\necho \"$last\"\n");
    fx.write(
        "bin/cmd",
        &format!(
            "#!/bin/sh\necho \"$*\" >> {}\ncase \"$*\" in *fsutil*) echo 'The system cannot find the file specified.'; exit 1;; esac\nexit 0\n",
            fx.p("calls").display()
        ),
    );
    fx.write(
        "bin/powershell",
        &format!("#!/bin/sh\necho \"$*\" >> {}\n{answer}", fx.p("calls").display()),
    );
    for n in ["bin/cygpath", "bin/cmd", "bin/powershell"] {
        std::fs::set_permissions(fx.p(n), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut cmd = TestCommand::new("sh");
    cmd.args(["-c", "exec 2>&1; exec bash -e -o pipefail \"$0\" ui"])
        .arg(repo().join("conformance/ci/tag-node-caches.sh"))
        .current_dir(fx.p("ws"))
        .path_first(&fx.p("bin"))
        .env("RUNNER_TEMP", fx.p("tmp"))
        .env("GITHUB_ENV", fx.p("github-env"))
        .env("GITHUB_RUN_ID", "9");
    cmd.output().unwrap()
}

// ---- host-tools ----

const PIN: &str = "0.9.149";

fn host_tools(os: &'static str) -> Step {
    Step {
        shell: vec!["conformance/ci/host/host-tools.sh"],
        shell_env: vec![],
        rust: vec!["host-tools"],
        env: vec![("RUNNER_OS", os.to_string()), ("PADDOCK_CI_SLOT", "s1".into())],
        cwd: None,
    }
}

fn nextest(fx: &Fx, dir: &str, version: &str) {
    fx.stand_in(&format!("{dir}/cargo-nextest"))
        .stdout(&format!("cargo-nextest {version} (x)"))
        .install()
        .unwrap();
}

#[test]
fn host_tools_keeps_the_pinned_program_and_checks_the_version_on_every_runner() {
    // A download fails the test: a kept or image copy must not be fetched again.
    let kept = |fx: &Fx| {
        fx.shim("curl", |a| a.stderr("curl was called").exit(7));
        nextest(fx, &format!("home/.paddock-ci/tools/cargo-nextest/{PIN}"), PIN);
    };
    let seen = same(&kept, &host_tools("macOS"));
    assert_eq!(seen.code, 0, "{seen:?}");
    assert!(
        seen.github_path
            .contains(&format!("<ROOT>/home/.paddock-ci/tools/cargo-nextest/{PIN}")),
        "{seen:?}"
    );
    assert!(seen.stdout.ends_with(&format!("cargo-nextest {PIN}")), "{seen:?}");
    // A kept copy of another version fails the check.
    let stale = same(
        &|fx| nextest(fx, &format!("home/.paddock-ci/tools/cargo-nextest/{PIN}"), "0.9.1"),
        &host_tools("macOS"),
    );
    assert_eq!(stale.code, 1);
    assert!(
        stale
            .stdout
            .contains(&format!("::error::cargo-nextest is 0.9.1 on this runner, the pin is {PIN}")),
        "{stale:?}"
    );
    // Linux: the image's copy only, nothing exported; a missing one is an error.
    let image = same(&|fx| nextest(fx, "bin", PIN), &host_tools("Linux"));
    assert_eq!((image.code, image.github_path.as_str()), (0, ""));
    let missing = same(&|_| {}, &host_tools("Linux"));
    assert_eq!(missing.code, 1);
    assert!(missing.stdout.contains("cargo-nextest is missing on this runner"), "{missing:?}");
}

// ---- sccache-stats ----

fn sccache_stats(port: Option<&'static str>) -> Step {
    Step {
        // No shell twin any more (670): the answers are the recorded files of `tests/golden/host-steps`.
        shell: vec![],
        shell_env: vec![],
        rust: vec!["sccache-stats"],
        // The job's cgroup folder is a parameter of both (an absent folder prints no memory line, on any OS, so the real machine's
        // numbers never reach the parity check).
        env: port
            .map(|p| vec![("SCCACHE_SERVER_PORT", p.to_string())])
            .unwrap_or_default()
            .into_iter()
            .chain([("PADDOCK_CGROUP_DIR", "<ROOT>/cgroup".to_string())])
            .collect(),
        cwd: None,
    }
}

#[test]
fn sccache_stats_ends_with_the_jobs_own_memory_in_both_and_says_a_kill_in_words() {
    let put = |fx: &Fx, files: &[(&str, &str)]| {
        std::fs::create_dir_all(fx.p("cgroup")).unwrap();
        for (f, v) in files {
            std::fs::write(fx.p(&format!("cgroup/{f}")), v).unwrap();
        }
    };
    let shim = |fx: &Fx| fx.shim("sccache", |a| a.stdout("Compile requests 10"));
    let ok = same(
        &|fx| {
            shim(fx);
            put(
                fx,
                &[
                    ("memory.peak", "3145728000\n"),
                    ("memory.current", "1048576000\n"),
                    ("memory.events", "oom 0\noom_kill 0\n"),
                ],
            );
        },
        &sccache_stats(Some("4501")),
    );
    assert!(ok.stdout.contains("peak 3000 MB, current 1000 MB, oom_kill 0"), "{ok:?}");
    assert!(!ok.stdout.contains("lowest free"), "no invented free-memory figure: {ok:?}");
    assert!(
        ok.stdout.contains("host at the end of the job: READING"),
        "the host reading is logged at the end: {ok:?}"
    );
    assert!(!ok.stdout.contains("::error::"), "{ok:?}");
    let killed = same(
        &|fx| {
            shim(fx);
            put(fx, &[("memory.peak", "2097152\n"), ("memory.events", "oom 1\noom_kill 1\n")]);
        },
        &sccache_stats(Some("4501")),
    );
    assert!(killed.stdout.contains("peak 2 MB, current unknown, oom_kill 1"), "{killed:?}");
    assert!(
        killed
            .stdout
            .contains("::error::1 process(es) of this job were killed for lack of memory"),
        "{killed:?}"
    );
    // A folder with nothing readable in it is not measured, never a pass; the off state prints it too.
    let empty = same(
        &|fx| {
            shim(fx);
            put(fx, &[]);
        },
        &sccache_stats(None),
    );
    assert!(
        empty.stdout.contains("not measured: memory.peak, memory.current and memory.events"),
        "{empty:?}"
    );
}

#[test]
fn sccache_stats_prints_the_statistics_and_stops_only_the_jobs_own_server() {
    let shim = |fx: &Fx| fx.shim("sccache", |a| a.stdout("Compile requests 10"));
    let own = same(&shim, &sccache_stats(Some("4501")));
    assert_eq!(
        own.calls, "sccache --show-stats token=\nsccache --stop-server token=",
        "the token never reaches sccache"
    );
    assert!(own.stdout.contains("Compile requests 10"), "{own:?}");
    // No port of the job's own: sccache is never called (a server on the default port is not this job's), and the line says so.
    let default_port = same(&shim, &sccache_stats(None));
    assert_eq!(default_port.calls, "", "no call without the job's port");
    assert!(
        default_port
            .stdout
            .contains("not measured: the job's server did not start (setup-rust set no server address)"),
        "{default_port:?}"
    );
    assert!(!default_port.stdout.contains("Compile requests"), "{default_port:?}");
    let mut off = sccache_stats(Some("4501"));
    off.env.push(("PADDOCK_SCCACHE_STATE", "off:start-failed-twice".to_string()));
    let off = same(&shim, &off);
    assert_eq!(off.calls, "", "an off state asks nobody, whatever port the environment carries");
    assert!(
        off.stdout
            .contains("not measured: the job's server did not start (start-failed-twice)"),
        "{off:?}"
    );
    same(&|_| {}, &sccache_stats(None));
    let broken = same(&|fx| fx.shim("sccache", |a| a.exit(2)), &sccache_stats(Some("4501")));
    assert!(broken.stdout.contains("::notice::sccache statistics are unavailable"), "{broken:?}");
}

// ---- build-folder ----

fn build_folder(os: &'static str, name: &'static str, slot: &'static str) -> Step {
    let mut env = vec![("RUNNER_OS", os.to_string())];
    if !slot.is_empty() {
        env.push(("PADDOCK_CI_SLOT", slot.to_string()));
    }
    Step {
        // No shell twin any more (670): the answers are the recorded files of `tests/golden/host-steps`.
        shell: vec![],
        shell_env: vec![],
        rust: vec!["build-folder", "<ROOT>/ws", name],
        env,
        cwd: None,
    }
}

fn cargo_ws(fx: &Fx, include: bool) {
    fx.write(
        "ws/.cargo/config.toml",
        if include {
            "include = [{ path = \"ci.toml\", optional = true }]\n"
        } else {
            "[alias]\n"
        },
    );
    fx.write("ws/.cargo/ci.toml", "# left by an earlier job\n");
}

#[test]
fn build_folder_writes_the_kept_folder_to_the_included_ci_toml_and_target_in_a_container() {
    let host = same(&|fx| cargo_ws(fx, true), &build_folder("macOS", "spotter-rust", "s1"));
    assert!(
        host.tree.iter().any(|l| l.starts_with("f ws/.cargo/ci.toml")
            && l.contains("[build]\\ntarget-dir = '<ROOT>/home/.paddock-ci/target-spotter-rust-s1'\\n")
            && l.ends_with(
                "[target.'cfg(all())']\\nrustflags = ['--remap-path-prefix=<ROOT>/home/.paddock-ci/target-spotter-rust-s1=/paddock-target']\\n\""
            )),
        "cargo reads the folder from the included ci.toml, and the folder is remapped to one fixed name: {:?}",
        host.tree
    );
    // A container, a second slot, a config without the include, a bad name and a host job without a slot.
    for (os, name, slot, include, code) in [
        ("Linux", "x", "", true, 0),
        ("macOS", "x", "s2", true, 0),
        ("macOS", "x", "s1", false, 1),
        ("macOS", "a b", "s1", true, 1),
        ("macOS", "x", "", true, 1),
    ] {
        let seen = same(&move |fx| cargo_ws(fx, include), &build_folder(os, name, slot));
        assert_eq!(seen.code, code, "{os} {name} {slot} {include}: {seen:?}");
    }
    // A relocated CI home (a runner's external disk): the job slot's folder is made there, and a home that is not mounted fails the step
    // and is not made (the job stops rather than fill the internal disk). Cases the JavaScript test of the script alone had.
    let relocated = |home: &'static str| {
        let mut step = build_folder("macOS", "x-app", "s1");
        step.env.push(("PADDOCK_CI_HOME", home.to_string()));
        step
    };
    let there = same(
        &|fx| {
            cargo_ws(fx, true);
            std::fs::create_dir_all(fx.p("disk")).unwrap();
        },
        &relocated("<ROOT>/disk"),
    );
    assert_eq!(there.code, 0, "{there:?}");
    assert!(there.tree.iter().any(|l| l == "d disk/target-x-app-s1"), "{:?}", there.tree);
    let gone = same(&|fx| cargo_ws(fx, true), &relocated("<ROOT>/unmounted"));
    assert_ne!(gone.code, 0, "{gone:?}");
    assert!(!gone.tree.iter().any(|l| l.contains("unmounted")), "{:?}", gone.tree);
}

// ---- prune ----

fn prune_folder(dir: &'static str, cap: &'static str) -> Step {
    Step {
        shell: vec!["tools/prune-build-folders.sh", dir, cap],
        shell_env: vec![],
        rust: vec!["prune-folder", dir, cap],
        env: vec![("PADDOCK_PRUNE_UNIT", "kb".into())],
        cwd: None,
    }
}

#[test]
fn prune_folder_removes_the_incremental_caches_first_then_the_folder_and_never_follows_a_link() {
    let layout = |incremental: usize, deps: usize| {
        move |fx: &Fx| {
            fx.big("ci/build/debug/incremental", incremental);
            // conformance: layout-guess — the prune code never names `deps`; its tests use it only as filler data for a build folder to prune
            fx.big("ci/build/debug/deps", deps);
        }
    };
    let under = same(&layout(100, 1), &prune_folder("<ROOT>/ci/build", "100000"));
    assert_eq!(under.stdout, "");
    let first = same(&layout(400, 50), &prune_folder("<ROOT>/ci/build", "300"));
    assert!(
        first.stdout.contains("removing incremental caches") && !first.tree.iter().any(|l| l.contains("incremental")),
        "{first:?}"
    );
    let still = same(&layout(10, 400), &prune_folder("<ROOT>/ci/build", "300"));
    assert!(
        still.stdout.contains("still ") && !still.tree.iter().any(|l| l.contains("ci/build")),
        "{still:?}"
    );
    same(&|_| {}, &prune_folder("<ROOT>/ci/nope", "1"));
    let linked = same(
        &|fx| {
            fx.big("real/incremental", 500);
            std::fs::create_dir_all(fx.p("ci")).unwrap();
            std::os::unix::fs::symlink(fx.p("real"), fx.p("ci/link")).unwrap();
        },
        &prune_folder("<ROOT>/ci/link", "1"),
    );
    assert!(
        linked.tree.iter().any(|l| l.starts_with("f real/incremental/blob")),
        "the target of a link is left alone"
    );
    // A bad cap is a usage error in both (the messages go to standard error).
    let bad = same(&layout(1, 1), &prune_folder("<ROOT>/ci/build", "many"));
    assert_eq!(bad.code, 2);
}

/// The size both sides compare is the same number by design, not by luck: the larger of the allocated kilobytes and the length of
/// the regular files (hard links once, the total rounded up). Folder lengths are not content: GNU `du --apparent-size` counts them
/// as 0 while BSD `du -A` counts them and rounds each entry up, and Rust counted them too, so a folder of empty folders was 0 KB in
/// the shell and 1 KB in Rust on btrfs (OrbStack, where an empty folder has 0 blocks and a length of 18 bytes), and 2 KB in the
/// shell against 1 KB in Rust on APFS. Folder blocks are not content either: ext4 gives each folder 4 KiB, so both sides once called
/// this layout 20 KiB on CI's Linux runner (run 8138).
#[test]
fn prune_folder_sizes_count_file_content_only_the_same_on_every_file_system() {
    let empty_folders = |fx: &Fx| {
        for d in ["ci/build/debug/incremental", "ci/build/dist", "ci/build/release"] {
            std::fs::create_dir_all(fx.p(d)).unwrap();
        }
    };
    for cap in ["1", "2"] {
        let kept = same(&empty_folders, &prune_folder("<ROOT>/ci/build", cap));
        assert_eq!(kept.stdout, "", "a folder of empty folders is 0 KB under a cap of {cap}");
    }
}

/// A folder the runner's user cannot read (another user's leftover, a locked cache) must not change the size: GNU `find` then exits
/// non-zero, and the script's old `stat -c ... || stat -f ...` ran BSD's form on GNU, whose file-system lines (`ID: 12e9...`) awk
/// read as a size of about 1.2e10, so a folder under its cap was removed. Only a user other than root sees it (root reads the
/// folder); the test says so and checks nothing as root.
#[test]
#[cfg(unix)]
fn prune_folder_with_an_unreadable_subfolder_keeps_a_folder_under_its_cap() {
    use std::os::unix::fs::PermissionsExt;
    let setup = |fx: &Fx| {
        fx.big("ci/build/debug/data", 8);
        fx.big("ci/build/locked/inner", 4);
        std::fs::set_permissions(fx.p("ci/build/locked"), std::fs::Permissions::from_mode(0o000)).unwrap();
    };
    let unlock = |fx: &Fx| {
        let locked = fx.p("ci/build/locked");
        if locked.exists() {
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    };
    let (a, b) = (fixture(), fixture());
    setup(&a);
    setup(&b);
    if std::fs::read_dir(a.p("ci/build/locked")).is_ok() {
        unlock(&a);
        unlock(&b);
        return skip_note("running as root, which reads a 000 folder: the unreadable case cannot be made here (run it as another user)");
    }
    let step = prune_folder("<ROOT>/ci/build", "100000");
    let shell = run_one(&a, &step, false);
    let rust = run_one(&b, &step, true);
    unlock(&a);
    unlock(&b);
    assert_eq!(shell, rust, "the shell (left) and the Rust command (right) differ");
    assert_eq!(rust.stdout, "", "12 KB is under a cap of 100000 KB: nothing is removed");
}

fn skip_note(why: &str) {
    eprintln!("not measured: {why}");
}

fn prune_ci(dir: &'static str, slot: &'static str, drop: bool) -> Step {
    let mut shell = vec!["tools/prune-ci-build-folder.sh", dir, "1"];
    let mut rust = vec!["prune-build-folder", "--max-gb", "1"];
    if drop {
        shell.push("--drop-bundles");
        rust.push("--drop-bundles");
    }
    let mut env = vec![
        ("PADDOCK_PRUNE_UNIT", "kb".to_string()),
        ("RUNNER_OS", "macOS".into()),
        ("PADDOCK_BUILD_FOLDER", dir.to_string()),
    ];
    if !slot.is_empty() {
        env.push(("PADDOCK_CI_SLOT", slot.to_string()));
    }
    Step {
        shell,
        shell_env: vec![],
        rust,
        env,
        cwd: None,
    }
}

#[test]
fn prune_build_folder_caps_only_this_jobs_kept_folder_and_leaves_everything_else_alone() {
    let setup = |fx: &Fx| {
        fx.big("home/.paddock-ci/target-app-app-s1/debug/incremental", 3000);
        fx.big("home/.paddock-ci/target-app-app-s1/dist/bundle", 10);
        fx.big("home/.paddock-ci/target-app-app-s2/debug/incremental", 3000);
        fx.big("home/.paddock-ci/notes/debug/incremental", 3000);
        fx.big("home/Documents/debug/incremental", 3000);
        std::os::unix::fs::symlink(fx.p("home/.paddock-ci/target-app-app-s1"), fx.p("home/.paddock-ci/target-link")).unwrap();
    };
    let own = same(&setup, &prune_ci("<ROOT>/home/.paddock-ci/target-app-app-s1", "s1", true));
    assert!(
        !own.tree
            .iter()
            .any(|l| l.contains("target-app-app-s1/debug/incremental") || l.contains("dist/bundle")),
        "{own:?}"
    );
    for (dir, slot) in [
        ("<ROOT>/home/.paddock-ci/target-app-app-s2", "s1"),
        ("<ROOT>/home/.paddock-ci/target-app-app-s1", ""),
        ("<ROOT>/home", "s1"),
        ("/", "s1"),
        ("<ROOT>/home/.paddock-ci/notes", "s1"),
        ("<ROOT>/home/.paddock-ci/target-link", "s1"),
        ("<ROOT>/home/.paddock-ci", "s1"),
        ("<ROOT>/home/.paddock-ci/target-app-app-s1/../../Documents", "s1"),
    ] {
        let seen = same(&setup, &prune_ci(dir, slot, false));
        assert_eq!(seen.code, 0, "{dir}");
        assert!(
            seen.tree.iter().any(|l| l.starts_with("f home/Documents/debug/incremental/blob")),
            "{dir} must not delete the user's files"
        );
    }
}

// ---- host-cleanup ----

fn cleanup(args: Vec<&'static str>, extra: Vec<(&'static str, String)>) -> Step {
    let mut shell = vec!["tools/host-cleanup.sh"];
    shell.extend(args.iter().copied());
    let mut rust = vec!["host-cleanup"];
    rust.extend(args.iter().copied());
    let mut env = vec![
        ("RUNNER_OS", "macOS".to_string()),
        ("PADDOCK_CI_SLOT", "s2".into()),
        ("PADDOCK_JOB_TEMP", "<ROOT>/tmp".into()),
        ("RUNNER_TEMP", "<ROOT>/tmp".into()),
    ];
    env.extend(extra);
    Step {
        shell,
        shell_env: vec![],
        rust,
        env,
        cwd: Some("work"),
    }
}

fn cleanup_fx(fx: &Fx) {
    std::fs::create_dir_all(fx.p("work")).unwrap();
    for d in ["tmp/pitwall-abc", "tmp/pitwall-def", "tmp/other-job"] {
        std::fs::create_dir_all(fx.p(d)).unwrap();
    }
    fx.write("work/dist/x", "1");
    fx.write("work/app/dist/y", "2");
    // Nothing is running that the shim lists, and ps itself is the shim: the real process table is never read or touched (ER-14).
    fx.stand_in("bin/pkill").install().unwrap();
    fx.stand_in("bin/ps").install().unwrap();
}

fn pkill_env(args: &mut Vec<(&'static str, String)>) {
    args.push(("PADDOCK_PKILL", "<ROOT>/bin/pkill".into()));
    args.push(("PADDOCK_PS", "<ROOT>/bin/ps".into()));
}

#[test]
fn host_cleanup_removes_only_this_jobs_prefixed_temp_folders_and_keeps_build_outputs_unless_asked() {
    let mut env = vec![("PADDOCK_BUILD_FOLDER", "/ci/target-pitwall-app-s2".to_string())];
    pkill_env(&mut env);
    let seen = same(
        &cleanup_fx,
        &cleanup(
            vec![
                "--id",
                "pitwall",
                "--process-pattern",
                "{build}/debug/pitwall-server",
                "--process-pattern",
                "fake[-_]engine",
                "--process-pattern",
                "chrome-{slot}",
            ],
            env.clone(),
        ),
    );
    assert!(
        seen.stdout.contains("skipped the process pattern 'chrome-{slot}'")
            && seen
                .stdout
                .contains("skipped the process pattern 'fake[-_]engine': it is not anchored"),
        "{seen:?}"
    );
    assert!(
        !seen.tree.iter().any(|l| l.contains("tmp/pitwall-")) && seen.tree.contains(&"d tmp/other-job".to_string()),
        "{:?}",
        seen.tree
    );
    assert!(
        seen.tree.iter().any(|l| l.starts_with("f work/dist/x")),
        "build outputs stay without --build-outputs"
    );
    let with = same(&cleanup_fx, &cleanup(vec!["--id", "pitwall", "--build-outputs"], env));
    assert!(
        !with.tree.iter().any(|l| l.contains("work/dist") || l.contains("work/app/dist")),
        "{with:?}"
    );
}

#[test]
fn host_cleanup_without_a_temp_folder_leaves_the_shared_temp_alone_and_refuses_bad_arguments_with_exit_2() {
    let mut env = vec![("TMPDIR", "<ROOT>/shared".to_string())];
    pkill_env(&mut env);
    let setup = |fx: &Fx| {
        cleanup_fx(fx);
        std::fs::create_dir_all(fx.p("shared/pitwall-it-other-job")).unwrap();
    };
    let mut no_temp = cleanup(vec!["--id", "pitwall", "--temp-prefix", "pitwall-it-"], env.clone());
    no_temp.env.retain(|(k, _)| *k != "PADDOCK_JOB_TEMP" && *k != "RUNNER_TEMP");
    let seen = same(&setup, &no_temp);
    assert!(seen.stdout.contains("no temp folder of this job"), "{seen:?}");
    assert!(seen.tree.contains(&"d shared/pitwall-it-other-job".to_string()));
    for bad in [vec![], vec!["--id", "Bad Id"], vec!["--id", "x", "--temp-prefix", "../"]] {
        assert_eq!(same(&cleanup_fx, &cleanup(bad, env.clone())).code, 2);
    }
    assert_eq!(same(&cleanup_fx, &cleanup(vec!["--id", "x", "--temp-prefix", "job-"], env)).code, 0);
}

#[test]
fn host_cleanup_names_a_process_that_survives_the_same_way_in_both() {
    // The table is a shim that lists one process of this job, one of another slot and an unrelated one, with a pid no process has;
    // the process is never real, so nothing is ended in either implementation (ER-14) and the leak check names the survivor.
    let setup = |fx: &Fx| {
        cleanup_fx(fx);
        fx.stand_in("bin/ps")
            .stdout(" 3999999999 /ci/target-pitwall-app-s2/debug/pitwall-server --fake")
            .stdout(" 3999999998 /ci/target-pitwall-app-s3/debug/pitwall-server --fake")
            .stdout(" 3999999997 /usr/bin/other")
            .install()
            .unwrap();
    };
    let mut env = vec![("PADDOCK_BUILD_FOLDER", "/ci/target-pitwall-app-s2".to_string())];
    pkill_env(&mut env);
    let seen = same(
        &setup,
        &cleanup(
            vec!["--id", "pitwall", "--process-pattern", "{build}[/\\\\]debug[/\\\\]pitwall-server"],
            env,
        ),
    );
    assert!(
        seen.stdout
            .contains("::warning::host-cleanup: processes of this job are still running after the clean-up"),
        "{seen:?}"
    );
    assert!(
        seen.stdout
            .contains("3999999999 /ci/target-pitwall-app-s2/debug/pitwall-server --fake"),
        "{seen:?}"
    );
    assert!(
        !seen.stdout.contains("3999999998") && !seen.stdout.contains("3999999997"),
        "only this job's processes: {seen:?}"
    );
}

/// The Rust command really ends a process of the job (a child of this test whose command line names the job's temp folder), asks it
/// first and leaves one of another job alone: through `paddock_proc` after the identity check (rule 53). The shell did it with pkill.
#[test]
fn host_cleanup_ends_a_real_process_of_the_job_and_only_that_one() {
    let fx = fixture();
    // The real `ps` and the real process table: no shim of either on this fixture's PATH.
    std::fs::create_dir_all(fx.p("work")).unwrap();
    let spawn = |dir: &str| {
        std::fs::create_dir_all(fx.p(dir)).unwrap();
        paddock_proc::command("perl")
            .arg("-e")
            .arg("sleep 30")
            .arg(fx.p(&format!("{dir}/marker-x")))
            .spawn()
            .unwrap()
    };
    let mut mine = spawn("tmp");
    let mut theirs = spawn("other-job-tmp");
    // Both have started `perl`; wait until the table shows them before the clean-up looks (a poll on the condition, never a sleep).
    let ps_lists = |marker: &Path| {
        let out = paddock_proc::command("ps").args(["-axo", "pid=,command="]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).contains(&marker.display().to_string())
    };
    assert!(paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, || ps_lists(
        &fx.p("tmp/marker-x")
    ) && ps_lists(
        &fx.p("other-job-tmp/marker-x")
    )));
    let mut env: Vec<(String, String)> = base_env(&fx);
    env.extend([("RUNNER_OS", "macOS"), ("PADDOCK_CI_SLOT", "s2")].map(|(k, v)| (k.to_string(), v.to_string())));
    env.push(("PADDOCK_JOB_TEMP".into(), fx.p("tmp").display().to_string()));
    env.push(("RUNNER_TEMP".into(), fx.p("tmp").display().to_string()));
    let out = crate::dev_bin::command()
        .args(["ci", "host-cleanup", "--id", "pitwall", "--process-pattern", "{tmp}[/\\\\]marker-x"])
        .current_dir(fx.p("work"))
        .envs(env)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stdout));
    let status = mine.wait().unwrap();
    assert!(!status.success(), "the job's process was ended: {status:?}");
    assert!(theirs.try_wait().unwrap().is_none(), "another job's process runs on");
    theirs.kill().unwrap();
    theirs.wait().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("still running"), "{text}");
}

// ---- kept-clone ----

const KEPT_PROFILES: &str =
    "exclude lean big/ large\nexclude lean apps/*/docs/pics shots\nexclude full nothing/ nothing\nbootstrap .gitea\n";

/// `git` in `dir` with a fixed identity and dates (both fixtures get the same commit ids) and no user or system configuration.
fn git(fx: &Fx, dir: &Path, args: &[&str]) -> String {
    let out = paddock_proc::command("git")
        .args(["-c", "protocol.file.allow=always", "-c", "init.defaultBranch=main"])
        .args(args)
        .current_dir(dir)
        .env("HOME", fx.p("home"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// An origin that allows partial clones and fetches by commit (as the Gitea server does) with one commit, and the job's bootstrap
/// checkout of it at `work/abc/hostexecutor` (what `actions/checkout` leaves, with its credential header), and the profile file.
/// No git of the fixture or of the step starts background maintenance (`kept_fixture_repos_start_no_background_git_maintenance`): a
/// detached `git maintenance run --auto` outlives its command and writes into the repositories the test copies and compares.
fn kept_fixture(fx: &Fx) {
    fx.write("home/.gitconfig", "[maintenance]\n\tauto = false\n[gc]\n\tauto = 0\n");
    let (repo, origin) = (fx.p("work-repo"), fx.p("origin.git"));
    std::fs::create_dir_all(&repo).unwrap();
    git(fx, &repo, &["init", "-q"]);
    for (rel, text) in [
        ("crates/a/lib.rs", "one"),
        ("big/shot.png", "png"),
        ("apps/x/docs/pics/s.png", "png"),
        ("apps/x/docs/guide.md", "guide"),
        (".gitignore", "target/\n"),
    ] {
        fx.write(&format!("work-repo/{rel}"), text);
    }
    git(fx, &repo, &["add", "-A"]);
    git(fx, &repo, &["commit", "-qm", "one"]);
    git(fx, fx.root().as_path(), &["clone", "-q", "--bare", "work-repo", "origin.git"]);
    // The server's partial-clone settings and the work repository's `origin`, written into the two config files: two `git config` and
    // one `git remote add` would be three starts for the same text (ER-20).
    let append = |file: PathBuf, text: String| {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(file).unwrap();
        f.write_all(text.as_bytes()).unwrap();
    };
    append(
        origin.join("config"),
        "[uploadpack]\n\tallowFilter = true\n\tallowAnySHA1InWant = true\n".into(),
    );
    append(
        repo.join(".git/config"),
        format!(
            "[remote \"origin\"]\n\turl = file://{}\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n",
            paddock_testkit::path::text(&origin)
        ),
    );
    // The server's main (the branch every CI job's base is): the fixture's first commit is on it, whatever the local default branch is.
    git(fx, &repo, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
    fx.write("profiles.txt", KEPT_PROFILES);
    std::fs::remove_dir_all(fx.p("work/abc/hostexecutor")).unwrap();
    bootstrap_at(fx, &git(fx, &repo, &["rev-parse", "HEAD"]));
}

/// The job's bootstrap checkout at `sha` (made again when it is not there yet).
fn bootstrap_at(fx: &Fx, sha: &str) {
    let ws = fx.p("work/abc/hostexecutor");
    let url = format!("file://{}", paddock_testkit::path::text(fx.p("origin.git")));
    if !ws.exists() {
        git(fx, &fx.root(), &["clone", "-q", "--no-checkout", &url, "work/abc/hostexecutor"]);
        git(
            fx,
            &ws,
            &[
                "config",
                "http.https://example.invalid/.extraheader",
                "AUTHORIZATION: basic SECRETTOKEN",
            ],
        );
    }
    git(fx, &ws, &["fetch", "-q", "origin", sha]);
    git(fx, &ws, &["-c", "advice.detachedHead=false", "checkout", "-q", "--detach", sha]);
}

/// A later job: the runner gives it a new work folder (the old one, a link into the kept clone on macOS, is gone) checked out at the
/// origin's newest commit.
fn fresh_job(fx: &Fx) {
    let ws = fx.p("work/abc/hostexecutor");
    match std::fs::symlink_metadata(&ws) {
        Ok(m) if m.file_type().is_symlink() => std::fs::remove_file(&ws).unwrap(),
        Ok(_) => std::fs::remove_dir_all(&ws).unwrap(),
        Err(_) => {}
    }
    bootstrap_at(fx, &git(fx, &fx.p("work-repo"), &["rev-parse", "HEAD"]));
}

/// A new commit on the origin; returns its id.
fn kept_commit(fx: &Fx, rel: &str, text: &str, msg: &str) -> String {
    let repo = fx.p("work-repo");
    fx.write(&format!("work-repo/{rel}"), text);
    git(fx, &repo, &["add", "-A"]);
    git(fx, &repo, &["commit", "-qm", msg]);
    git(fx, &repo, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
    git(fx, &repo, &["rev-parse", "HEAD"])
}

fn kept_step(os: &'static str, profile: &'static str, extra: Vec<(&'static str, String)>) -> Step {
    let mut env = vec![
        ("RUNNER_OS", os.to_string()),
        ("PADDOCK_CI_SLOT", "s1".into()),
        ("GITHUB_WORKSPACE", "<ROOT>/work/abc/hostexecutor".into()),
        ("GIT_CONFIG_NOSYSTEM", "1".into()),
    ];
    env.extend(extra);
    Step {
        shell: vec!["conformance/ci/kept-clone.sh"],
        shell_env: vec![
            ("NAME", "decryp7/paddock-crate".into()),
            ("PROFILE", profile.into()),
            ("KEPT_CLONE_PROFILES", "<ROOT>/profiles.txt".into()),
        ],
        rust: vec![
            "kept-clone",
            "--name",
            "decryp7/paddock-crate",
            "--profile",
            profile,
            "--profiles",
            "<ROOT>/profiles.txt",
        ],
        env,
        cwd: Some("work/abc/hostexecutor"),
    }
}

/// The slot's kept clone as git sees it: what a later job (or a person) would find, compared besides the folder tree (whose `.git`
/// objects differ in their packing, not in what they hold).
fn kept_facts(fx: &Fx) -> Vec<String> {
    let src = fx.p("home/.paddock-ci/src");
    let Some(stable) = std::fs::read_dir(&src).ok().and_then(|rd| {
        rd.flatten().map(|e| e.path()).find(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("decryp7_paddock-crate-"))
        })
    }) else {
        return vec!["facts: no kept clone".into()];
    };
    let q = |args: &[&str]| -> String {
        let out = paddock_proc::command("git")
            .args(args)
            .current_dir(&stable)
            .env("HOME", fx.p("home"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).replace(&fx.root().display().to_string(), "<ROOT>")
    };
    let mut keys: Vec<String> = q(&["config", "--local", "--list"])
        .lines()
        .map(|l| l.split('=').next().unwrap().to_string())
        .collect();
    keys.sort();
    vec![
        format!("facts: head {}", q(&["rev-parse", "HEAD"]).trim()),
        format!("facts: config keys {keys:?}"),
        format!("facts: files {:?}", q(&["ls-files", "-v"]).lines().collect::<Vec<_>>()),
        format!(
            "facts: status {:?}",
            q(&["status", "--porcelain", "--ignored"]).lines().collect::<Vec<_>>()
        ),
        format!("facts: marker {}", stable.join(".git/paddock-kept-clone").exists()),
        // What the Linux legs' full checkout has and a job reads (`git merge-base HEAD origin/main`): `none` when git cannot say.
        format!(
            "facts: merge-base with origin/main {}",
            Some(q(&["merge-base", "HEAD", "origin/main"]).trim().to_string())
                .filter(|m| !m.is_empty())
                .unwrap_or("none".into())
        ),
        // The commit's first parent: what `baseline::merge_base` reads where HEAD is main's tip (`none` when git cannot say).
        format!(
            "facts: first parent of HEAD {}",
            Some(q(&["rev-parse", "--verify", "-q", "HEAD^1"]).trim().to_string())
                .filter(|m| !m.is_empty())
                .unwrap_or("none".into())
        ),
        format!("facts: remote {}", q(&["config", "remote.origin.url"]).trim()),
    ]
}

fn run_kept(fx: &Fx, step: &Step, rust: bool) -> Seen {
    let mut seen = run_one(fx, step, rust);
    // The kept clone's own `.git` (and the bootstrap's) hold packs and logs that differ in bytes; `kept_facts` compares what they mean.
    seen.tree.retain(|l| !l.contains("/.git/"));
    seen.tree.extend(kept_facts(fx));
    seen
}

/// The shell on fixture `a` and the Rust command on fixture `b` at the same time (ADR 0103, `paddock_testkit::both`): two folders and
/// two processes that share nothing, so a parity check waits for the slower of the two, not for both one after the other (a
/// kept-clone test runs up to 24 jobs; one after the other they reached nextest's 60 s bound on the loaded CI Mac, runs 8054 and 8099).
fn run_kept_pair(a: &Fx, b: &Fx, shell: &Step, rust: &Step) -> (Seen, Seen) {
    paddock_testkit::both(|| run_kept(a, shell, false), || run_kept(b, rust, true))
}

/// Two kept fixtures, made at the same time (each is a handful of git commands; see [`run_kept_pair`]).
fn kept_fixtures() -> (Fx, Fx) {
    let make = || {
        let fx = fixture();
        kept_fixture(&fx);
        fx
    };
    paddock_testkit::both(make, make)
}

/// Both implementations on a fresh kept fixture each: a first job, then `between` (what a later job finds), then a second job.
/// Every job's result must agree; returns the Rust command's second result.
fn kept_twice(first: &Step, between: &dyn Fn(&Fx), second: &Step) -> Seen {
    let (a, b) = kept_fixtures();
    let (s1, r1) = run_kept_pair(&a, &b, first, first);
    assert_eq!(s1, r1, "the first job: the shell (left) and the Rust command (right) differ");
    for fx in [&a, &b] {
        between(fx);
        fresh_job(fx);
    }
    let (s2, r2) = run_kept_pair(&a, &b, second, second);
    assert_eq!(s2, r2, "the second job: the shell (left) and the Rust command (right) differ");
    r2
}

fn kept_once(setup: &dyn Fn(&Fx), step: &Step) -> Seen {
    let (a, b) = kept_fixtures();
    for fx in [&a, &b] {
        setup(fx);
    }
    let (s, r) = run_kept_pair(&a, &b, step, step);
    assert_eq!(s, r, "the shell (left) and the Rust command (right) differ");
    r
}

#[test]
fn kept_clone_creates_the_slots_clone_at_the_commit_without_the_excluded_paths() {
    let seen = kept_once(&|_| {}, &kept_step("macOS", "lean", vec![]));
    assert_eq!(seen.code, 0, "{seen:?}");
    assert!(seen.stdout.contains("kept-clone: ready: "), "{}", seen.stdout);
    assert!(seen.stdout.contains("(created, profile lean, 3 files)"), "{}", seen.stdout);
    assert!(
        seen.github_env
            .starts_with("PADDOCK_WORKSPACE=<ROOT>/home/.paddock-ci/src/decryp7_paddock-crate-s1"),
        "{seen:?}"
    );
    let t = &seen.tree;
    assert!(
        t.iter()
            .any(|l| l.starts_with("f home/.paddock-ci/src/decryp7_paddock-crate-s1/crates/a/lib.rs")),
        "{t:?}"
    );
    assert!(
        !t.iter()
            .any(|l| l.contains("crate-s1/big") || l.contains("crate-s1/apps/x/docs/pics")),
        "an excluded path is not checked out: {t:?}"
    );
    assert!(
        t.iter().any(|l| l.starts_with("l work/abc/hostexecutor -> ")),
        "macOS leaves a link: {t:?}"
    );
    assert!(!seen.stdout.contains("SECRETTOKEN"), "the credential header is never printed");
    // On a Windows runner the work folder stays (act holds it open); on Linux nothing is done.
    let win = kept_once(&|_| {}, &kept_step("Windows", "lean", vec![]));
    assert!(!win.tree.iter().any(|l| l.starts_with("l work/abc/hostexecutor")), "{:?}", win.tree);
    let linux = kept_once(&|_| {}, &kept_step("Linux", "lean", vec![]));
    assert_eq!(linux.stdout, "");
    assert!(linux.tree.contains(&"facts: no kept clone".to_string()));
}

#[test]
fn kept_clone_reuses_the_clone_and_leaves_a_clean_tree_whatever_the_last_job_left() {
    let step = kept_step("macOS", "lean", vec![]);
    let seen = kept_twice(
        &step,
        &|fx| {
            fx.write("home/.paddock-ci/src/decryp7_paddock-crate-s1/crates/a/untracked.rs", "x");
            fx.write("home/.paddock-ci/src/decryp7_paddock-crate-s1/target/ignored.bin", "x");
            fx.write("home/.paddock-ci/src/decryp7_paddock-crate-s1/crates/a/lib.rs", "modified");
            fx.write("home/.paddock-ci/src/decryp7_paddock-crate-s1/big/leak.txt", "leak");
            // The next job runs at the next commit.
            kept_commit(fx, "crates/a/lib.rs", "two", "two");
        },
        &step,
    );
    assert!(seen.stdout.contains("(reused, profile lean"), "{}", seen.stdout);
    assert!(seen.stdout.contains("kept-clone: clean: done"), "{}", seen.stdout);
    assert!(seen.tree.contains(&"facts: status []".to_string()), "{:?}", seen.tree);
    assert!(
        !seen.tree.iter().any(|l| l.contains("untracked.rs") || l.contains("leak.txt")),
        "{:?}",
        seen.tree
    );
}

/// A job on a branch commit has the server's main in its kept clone, and git can tell the branch's fork point from it (what the Linux legs'
/// full checkout gives): `git merge-base HEAD origin/main` is the commit the branch left main at. The clone is shallow and blobless (depth 1,
/// the speed reasons of ADR 0025), so main arrives as commits only. Nightly 9578, job 56989 (macOS paddock-dev, C186's live test): the
/// kept clone had no usable `origin/main`, `git merge-base HEAD origin/main` failed.
#[test]
fn kept_clone_has_the_servers_main_and_a_merge_base_with_it_for_a_branch_commit() {
    let step = kept_step("macOS", "lean", vec![]);
    let fork = std::sync::Mutex::new(String::new());
    let seen = kept_twice(
        &step,
        &|fx| {
            let repo = fx.p("work-repo");
            // Main moves on; the next job runs at a commit of a branch that left main at the first commit.
            *fork.lock().unwrap() = git(fx, &repo, &["rev-parse", "HEAD"]);
            kept_commit(fx, "crates/a/lib.rs", "two", "two");
            git(fx, &repo, &["checkout", "-q", "-b", "side", fork.lock().unwrap().as_str()]);
            fx.write("work-repo/crates/a/side.rs", "side");
            git(fx, &repo, &["add", "-A"]);
            git(fx, &repo, &["commit", "-qm", "side"]);
            git(fx, &repo, &["push", "-q", "origin", "HEAD:refs/heads/side"]);
        },
        &step,
    );
    let fork = fork.lock().unwrap().clone();
    assert_eq!(seen.code, 0, "{seen:?}");
    assert!(
        seen.tree.contains(&format!("facts: merge-base with origin/main {fork}")),
        "merge-base HEAD origin/main is the fork point {fork}: {:?}",
        seen.tree
    );
}

/// A job on main's own tip (a nightly of main): HEAD is its own merge base with `origin/main`, so the shrink-only checks
/// (`baseline::merge_base`) take `HEAD^1`. The reused clone has the first parent after several commits landed since it was made, and the
/// merge base is the tip. Control: a plain depth-1 clone of the same origin has no `HEAD^1`, so the probe can see the fault (nightlies 9578
/// and 9661 reported "shrink-only rule is not enforced here" for that).
#[test]
fn kept_clone_has_the_first_parent_of_main_tip_after_a_reused_clone_and_several_landings() {
    let step = kept_step("macOS", "lean", vec![]);
    let tip = std::sync::Mutex::new((String::new(), String::new()));
    let seen = kept_twice(
        &step,
        &|fx| {
            let repo = fx.p("work-repo");
            kept_commit(fx, "crates/a/lib.rs", "two", "two");
            kept_commit(fx, "crates/a/lib.rs", "three", "three");
            kept_commit(fx, "crates/a/lib.rs", "four", "four");
            let head = kept_commit(fx, "crates/a/lib.rs", "five", "five");
            let parent = git(fx, &repo, &["rev-parse", "HEAD^1"]);
            *tip.lock().unwrap() = (head, parent);
        },
        &step,
    );
    let (head, parent) = tip.lock().unwrap().clone();
    assert_eq!(seen.code, 0, "{seen:?}");
    assert!(
        seen.tree.contains(&format!("facts: merge-base with origin/main {head}")),
        "HEAD is main's tip and its own merge base: {:?}",
        seen.tree
    );
    assert!(
        seen.tree.contains(&format!("facts: first parent of HEAD {parent}")),
        "the first parent is there for baseline::merge_base: {:?}",
        seen.tree
    );
    // The positive control: the old behaviour (a depth-1 clone of the commit) has no first parent.
    let fx = fixture();
    kept_fixture(&fx);
    kept_commit(&fx, "crates/a/lib.rs", "two", "two");
    let url = format!("file://{}", paddock_testkit::path::text(fx.p("origin.git")));
    git(&fx, &fx.root(), &["clone", "-q", "--depth=1", "--no-tags", &url, "shallow"]);
    let old = paddock_proc::command("git")
        .args(["rev-parse", "--verify", "-q", "HEAD^1"])
        .current_dir(fx.p("shallow"))
        .env("HOME", fx.p("home"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(!old.status.success(), "a depth-1 clone has no first parent");
}

// The kept clone is made again, never reused, when it is foreign, unmarked, too big, broken or locked, and on a tag run. One test per
// case: together they ran 24 jobs one after the other, 26 s on a quiet Mac and past nextest's 60 s bound on the loaded CI Mac (runs 8054,
// 8099).

#[test]
fn kept_clone_makes_the_clone_again_when_it_is_foreign() {
    let step = kept_step("macOS", "lean", vec![]);
    // A config key this step did not write (it changes what git does): one warning naming it, a new clone.
    let seen = kept_twice(
        &step,
        &|fx| {
            let k = fx.p("home/.paddock-ci/src/decryp7_paddock-crate-s1");
            git(fx, &k, &["config", "--local", "core.autocrlf", "true"]);
            git(fx, &k, &["config", "--local", "core.fsmonitor", "touch /nonexistent/never"]);
        },
        &step,
    );
    assert!(
        seen.stdout.contains("carries the local git config key 'core.autocrlf'"),
        "{}",
        seen.stdout
    );
    assert!(seen.stdout.contains("(created, profile lean"), "{}", seen.stdout);
}

#[test]
fn kept_clone_makes_the_clone_again_when_it_is_unmarked() {
    // The marker is missing (an older layout's checkout): never reused.
    let step = kept_step("macOS", "lean", vec![]);
    let seen = kept_twice(
        &step,
        &|fx| std::fs::remove_file(fx.p("home/.paddock-ci/src/decryp7_paddock-crate-s1/.git/paddock-kept-clone")).unwrap(),
        &step,
    );
    assert!(seen.stdout.contains("(created, profile lean"), "{}", seen.stdout);
}

#[test]
fn kept_clone_makes_the_clone_again_when_it_is_too_big() {
    let step = kept_step("macOS", "lean", vec![]);
    let big = kept_step("macOS", "lean", vec![("PADDOCK_KEPT_CLONE_MAX_MIB", "0".into())]);
    let seen = kept_twice(&step, &|_| {}, &big);
    assert!(seen.stdout.contains("larger than 0 MiB; starting again"), "{}", seen.stdout);
}

#[test]
fn kept_clone_makes_the_clone_again_when_its_head_is_broken() {
    let step = kept_step("macOS", "lean", vec![]);
    let seen = kept_twice(
        &step,
        &|fx| fx.write("home/.paddock-ci/src/decryp7_paddock-crate-s1/.git/HEAD", "garbage\n"),
        &step,
    );
    assert!(seen.stdout.contains("(created, profile lean"), "{}", seen.stdout);
}

#[test]
fn kept_clone_makes_the_clone_again_when_it_is_stale_locked() {
    // A stale lock: the first bring-up fails on it, a new clone succeeds, and the failing command is named.
    let step = kept_step("macOS", "lean", vec![]);
    let seen = kept_twice(
        &step,
        &|fx| {
            fx.write("home/.paddock-ci/src/decryp7_paddock-crate-s1/.git/index.lock", "");
            kept_commit(fx, "crates/a/lib.rs", "two", "two");
        },
        &step,
    );
    assert!(
        seen.stdout.contains("kept-clone: git "),
        "the failing command is named: {}",
        seen.stdout
    );
    assert!(seen.stdout.contains("(created, profile lean"), "{}", seen.stdout);
}

#[test]
fn kept_clone_makes_the_clone_again_on_a_tag_run() {
    // The tag run never reuses a clone shared with branch jobs: the shell has FRESH=true, the Rust command --fresh.
    let (a, b) = kept_fixtures();
    let first = kept_step("macOS", "lean", vec![]);
    let _ = run_kept_pair(&a, &b, &first, &first);
    fresh_job(&a);
    fresh_job(&b);
    let mut shell_fresh = kept_step("macOS", "lean", vec![]);
    shell_fresh.shell_env.push(("FRESH", "true".into()));
    let mut rust_fresh = kept_step("macOS", "lean", vec![]);
    rust_fresh.rust.push("--fresh");
    let (s, r) = run_kept_pair(&a, &b, &shell_fresh, &rust_fresh);
    assert_eq!(s, r, "FRESH: the shell (left) and the Rust command (right) differ");
    assert!(
        r.stdout.contains("(created, profile lean") && !r.stdout.contains("kept-clone: clean"),
        "{}",
        r.stdout
    );
}

#[test]
fn kept_clone_falls_back_to_the_work_folder_and_fails_only_on_an_unknown_profile() {
    // The origin is gone: the clone cannot be made; the job builds from the work folder with one warning.
    let seen = kept_once(
        &|fx| {
            git(
                fx,
                &fx.p("work/abc/hostexecutor"),
                &[
                    "remote",
                    "set-url",
                    "origin",
                    &format!("file://{}", paddock_testkit::path::text(fx.root().join("no-such-origin.git"))),
                ],
            );
        },
        &kept_step("macOS", "lean", vec![]),
    );
    assert_eq!(seen.code, 0, "{seen:?}");
    assert!(seen.stdout.contains("building from the work folder"), "{}", seen.stdout);
    assert!(!seen.github_env.contains("PADDOCK_WORKSPACE"), "{seen:?}");
    // No slot: nothing to keep.
    let mut noslot = kept_step("macOS", "lean", vec![]);
    noslot.env.retain(|(k, _)| *k != "PADDOCK_CI_SLOT");
    let seen = kept_once(&|_| {}, &noslot);
    assert!(
        seen.stdout.contains("::warning::kept-clone: no kept folder of this job's slot"),
        "{}",
        seen.stdout
    );
    // The full profile leaves nothing out; an undeclared one is the one failure, with one ::error::.
    let full = kept_once(&|_| {}, &kept_step("macOS", "full", vec![]));
    assert!(full.tree.iter().any(|l| l.contains("crate-s1/big/shot.png")), "{:?}", full.tree);
    let bad = kept_once(&|_| {}, &kept_step("macOS", "nope", vec![]));
    assert_eq!(bad.code, 1);
    assert_eq!(
        bad.stdout.lines().filter(|l| l.starts_with("::error::")).count(),
        1,
        "{}",
        bad.stdout
    );
    assert!(
        bad.stdout
            .contains("kept-clone: profile 'nope' is not declared in <ROOT>/profiles.txt"),
        "{}",
        bad.stdout
    );
}

#[test]
fn kept_clone_plants_in_the_clone_do_not_act_in_the_next_job() {
    let step = kept_step("macOS", "lean", vec![]);
    let seen = kept_twice(
        &step,
        &|fx| {
            let k = fx.p("home/.paddock-ci/src/decryp7_paddock-crate-s1");
            // A hook that would leave a mark, an attributes file that would rewrite files, a link of the Angular cache to a kept folder.
            fx.stand_in("home/.paddock-ci/src/decryp7_paddock-crate-s1/.git/hooks/post-checkout")
                .writes(&fx.p("hook-ran"), "ran\n")
                .install()
                .unwrap();
            fx.write(
                "home/.paddock-ci/src/decryp7_paddock-crate-s1/.git/info/attributes",
                "* text eol=crlf\n",
            );
            fx.write("kept-angular-cache/cached.bin", "keep");
            std::fs::create_dir_all(k.join("ui/.angular")).unwrap();
            std::os::unix::fs::symlink(fx.p("kept-angular-cache"), k.join("ui/.angular/cache")).unwrap();
            kept_commit(fx, "crates/a/lib.rs", "two", "two");
        },
        &step,
    );
    assert!(
        !seen.tree.iter().any(|l| l.starts_with("f hook-ran")),
        "the planted hook did not run: {:?}",
        seen.tree
    );
    assert!(
        seen.tree.contains(&"f kept-angular-cache/cached.bin \"keep\"".to_string()),
        "the link's target survives: {:?}",
        seen.tree
    );
}

/// Every phase's own limit (`PADDOCK_KEPT_CLONE_TIMEOUT_<ID>`), the git word that makes it hang in a test, and its label. The two phases
/// that run no git (resolve, link) are in the Rust unit test of the setting (`ci_host::kept_clone`'s `phase_limit`).
const KEPT_PHASES: [(&str, &str, &str); 7] = [
    ("PADDOCK_KEPT_CLONE_TIMEOUT_RESOLVE", "", "resolve the job slot's kept folder"),
    ("PADDOCK_KEPT_CLONE_TIMEOUT_CREATE", " clone ", "create the clone"),
    ("PADDOCK_KEPT_CLONE_TIMEOUT_CLEAN", " reset ", "clean"),
    ("PADDOCK_KEPT_CLONE_TIMEOUT_FETCH", " fetch ", "fetch "),
    ("PADDOCK_KEPT_CLONE_TIMEOUT_CHECKOUT", " checkout ", "check out"),
    ("PADDOCK_KEPT_CLONE_TIMEOUT_VERIFY", " status ", "verify"),
    ("PADDOCK_KEPT_CLONE_TIMEOUT_LINK", "", "link "),
];

/// The environment of a hung-phase test: the hanging phase's own limit (1 s), the clock mark its git writes, and a bounded general
/// limit, which bounds every other phase and the hanging one until its mark (`HUNG_TEST_GENERAL_LIMIT`, with its measurement).
fn kept_hang_env(id: &'static str) -> Vec<(&'static str, String)> {
    vec![
        (id, "1".into()),
        ("PADDOCK_KEPT_CLONE_CLOCK_MARK", "<ROOT>/hang-mark".into()),
        (
            "PADDOCK_KEPT_CLONE_TIMEOUT",
            paddock_dev::ci_host::phase::HUNG_TEST_GENERAL_LIMIT.as_secs().to_string(),
        ),
    ]
}

#[test]
fn kept_clone_no_workflow_or_action_sets_the_clock_mark() {
    // The clock mark is for tests: a job that set it would bound each phase by the general limit until a mark that never comes.
    let mut seen = Vec::new();
    let mut stack = vec![repo().join(".gitea")];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if std::fs::read_to_string(&p).is_ok_and(|t| t.contains("PADDOCK_KEPT_CLONE_CLOCK_MARK")) {
                seen.push(p.display().to_string());
            }
        }
    }
    assert!(seen.is_empty(), "a workflow or action sets the tests' clock mark: {seen:?}");
}

/// One phase hangs (a git that sleeps on that phase's command) and only that phase has a short limit (1 s): it ends in a warning naming
/// it, the job never fails, and no other phase can meet a limit (they keep the default, 900 s). The hanging git writes the clock mark
/// as it starts (`PADDOCK_KEPT_CLONE_CLOCK_MARK`, ADR 0103 "Hang-point signal") and the 1 s counts from it on both sides, so the
/// phase's work before its git (sanitize, the sparse settings) cannot meet the limit under load: it once did in the shell and not in
/// Rust, and the two clones differed in their config keys. One test per phase: the five together
/// ran 20 jobs with two hung phases each one after the other, 33 s on a quiet Mac and past nextest's 60 s bound on the loaded CI Mac
/// (run 8099).
fn kept_phase_is_bounded_by_its_own_limit(id: &str) {
    let (id, word, label) = KEPT_PHASES.iter().find(|(i, ..)| *i == id).expect("a phase of KEPT_PHASES");
    assert!(!word.is_empty(), "{id} runs no git, so no git can hang in it");
    let real = String::from_utf8(TestCommand::new("sh").args(["-c", "command -v git"]).output().unwrap().stdout).unwrap();
    let real = real.trim().to_string();
    let shim = |fx: &Fx| {
        fx.stand_in("bin/git")
            .answers(Actions::new().execs(&Exec::program(&real)))
            .when(
                &Case::new().args_text_contains(word),
                Actions::new().writes(&fx.p("hang-mark"), "").sleeps(Duration::from_secs(30)),
            )
            .install()
            .unwrap();
    };
    let step = kept_step("macOS", "lean", kept_hang_env(id));
    // The clean phase runs only on a reused clone: a first job makes it, then the second job's clean hangs.
    let seen = if *id == "PADDOCK_KEPT_CLONE_TIMEOUT_CLEAN" {
        kept_twice(&kept_step("macOS", "lean", vec![]), &shim, &step)
    } else {
        kept_once(&shim, &step)
    };
    assert_eq!(seen.code, 0, "{id}: {seen:?}");
    let warned = format!("::warning::kept-clone: '{label}");
    assert!(
        seen.stdout
            .lines()
            .any(|l| l.starts_with(&warned) && l.contains("' did not finish within 1 s")),
        "{id}: the phase '{label}' ends at its own limit: {}",
        seen.stdout
    );
    // A hung clean is followed by a new clone, which has no clean phase: the job ends on that clone. Every other phase hangs again
    // on the new clone, and the job builds from the work folder.
    let end = if *id == "PADDOCK_KEPT_CLONE_TIMEOUT_CLEAN" {
        "(created, profile lean"
    } else {
        "building from the work folder"
    };
    assert!(seen.stdout.contains(end), "{id}: {}", seen.stdout);
    assert!(!seen.stdout.contains("::error::"), "{id}: {}", seen.stdout);
}

#[test]
fn kept_clone_the_create_phase_is_bounded_by_its_own_limit() {
    kept_phase_is_bounded_by_its_own_limit("PADDOCK_KEPT_CLONE_TIMEOUT_CREATE");
}

#[test]
fn kept_clone_the_clean_phase_is_bounded_by_its_own_limit() {
    kept_phase_is_bounded_by_its_own_limit("PADDOCK_KEPT_CLONE_TIMEOUT_CLEAN");
}

#[test]
fn kept_clone_the_fetch_phase_is_bounded_by_its_own_limit() {
    kept_phase_is_bounded_by_its_own_limit("PADDOCK_KEPT_CLONE_TIMEOUT_FETCH");
}

#[test]
fn kept_clone_the_checkout_phase_is_bounded_by_its_own_limit() {
    kept_phase_is_bounded_by_its_own_limit("PADDOCK_KEPT_CLONE_TIMEOUT_CHECKOUT");
}

#[test]
fn kept_clone_the_verify_phase_is_bounded_by_its_own_limit() {
    kept_phase_is_bounded_by_its_own_limit("PADDOCK_KEPT_CLONE_TIMEOUT_VERIFY");
}

#[test]
fn kept_clone_every_phase_that_runs_git_has_its_own_limit_test() {
    // conformance: no-clock-mark - reads the phase ids only; it runs no step and sets no limit
    // The tests above are one per phase that runs git; a phase added to KEPT_PHASES with a git word needs its own, or it is not tested.
    let tested = ["CREATE", "CLEAN", "FETCH", "CHECKOUT", "VERIFY"].map(|p| format!("PADDOCK_KEPT_CLONE_TIMEOUT_{p}"));
    let with_git: Vec<&str> = KEPT_PHASES.iter().filter(|(_, w, _)| !w.is_empty()).map(|(id, ..)| *id).collect();
    assert_eq!(with_git, tested.iter().map(String::as_str).collect::<Vec<_>>());
}

#[test]
fn kept_clone_a_phase_that_hangs_ends_in_one_warning_and_never_fails_the_job() {
    // A `git fetch` that sleeps: the fetch phase is bounded (1 s, its own limit; every other phase keeps the default, so a slow clone
    // under load cannot reach a limit), then the work folder is expanded to the profile.
    let real = String::from_utf8(TestCommand::new("sh").args(["-c", "command -v git"]).output().unwrap().stdout).unwrap();
    // The hanging fetch writes the clock mark as it starts; the 1 s counts from it (see kept_phase_is_bounded_by_its_own_limit).
    let setup = move |fx: &Fx| {
        fx.stand_in("bin/git")
            .answers(Actions::new().execs(&Exec::program(real.trim())))
            .when(
                &Case::new().args_text_contains(" fetch "),
                Actions::new().writes(&fx.p("hang-mark"), "").sleeps(Duration::from_secs(30)),
            )
            .install()
            .unwrap();
    };
    let seen = kept_once(
        &setup,
        &kept_step("macOS", "lean", kept_hang_env("PADDOCK_KEPT_CLONE_TIMEOUT_FETCH")),
    );
    assert_eq!(seen.code, 0, "{seen:?}");
    assert!(seen.stdout.contains("did not finish within 1 s"), "{}", seen.stdout);
    assert!(seen.stdout.contains("building from the work folder"), "{}", seen.stdout);
    assert!(!seen.stdout.contains("::error::"), "{}", seen.stdout);
}

#[test]
fn kept_clone_reads_of_the_work_folder_are_not_bound_by_the_phase_limit() {
    // conformance: no-clock-mark - the limit under test is the general one on reads outside any phase; the sleep is the thing timed
    // `PADDOCK_KEPT_CLONE_TIMEOUT` is seconds per phase. The shell reads the work folder's commit and origin before any phase, without
    // that limit; the Rust command bounded them by it, so under load (a `git rev-parse` over 1 s with the hung-phase test's 1 s limit,
    // 4 of 204 runs) it failed the job with `cannot read the commit and the origin` where the shell went on.
    let real = String::from_utf8(TestCommand::new("sh").args(["-c", "command -v git"]).output().unwrap().stdout).unwrap();
    let setup = move |fx: &Fx| {
        fx.stand_in("bin/git")
            .answers(Actions::new().execs(&Exec::program(real.trim())))
            .when(
                &Case::new().args_text_contains("/work/abc/hostexecutor rev-parse HEAD "),
                Actions::new().sleeps(Duration::from_secs(2)).execs(&Exec::program(real.trim())),
            )
            .install()
            .unwrap();
    };
    // The general limit is 1 s; every phase has its own (the default), so only the reads outside the phases could meet the 1 s.
    let mut env = vec![("PADDOCK_KEPT_CLONE_TIMEOUT", "1".to_string())];
    env.extend(KEPT_PHASES.iter().map(|(id, ..)| (*id, "900".to_string())));
    let seen = kept_once(&setup, &kept_step("macOS", "lean", env));
    assert_eq!(seen.code, 0, "{seen:?}");
    assert!(seen.stdout.contains("kept-clone: ready: "), "{}", seen.stdout);
}

#[test]
fn kept_fixture_repos_start_no_background_git_maintenance() {
    // `git commit`, `fetch` and a push's `receive-pack` start `git maintenance run --auto --detach`, which holds
    // `objects/maintenance.lock` after the command returns. `git clone --bare work-repo origin.git` copies the objects folder file by
    // file, the lock with it when the commit's maintenance still runs: under load one fixture's origin then carried the lock and the
    // other's did not (or the copy failed on the vanishing lock), and the parity of the two trees failed. Measured with the fixture's
    // commit-then-clone, 8 loops in parallel: 104 of 1200 clones copied the lock, 0 of 1200 with `maintenance.auto=false`.
    let fx = fixture();
    kept_fixture(&fx);
    // conformance: test-steps — eight `git config --get` reads in all: milliseconds, not a sum of jobs
    for (dir, path) in [
        ("work-repo", "/usr/bin:/bin"),
        ("origin.git", "/usr/bin:/bin"),
        ("work/abc/hostexecutor", "/usr/bin:/bin"),
        ("work-repo", &std::env::var("PATH").unwrap()),
    ] {
        // The step's environment (a cleared one, the fixture's HOME) and the fixture's own git (the test's PATH).
        let get = |key: &str| {
            let mut git = paddock_proc::command("git");
            git.args(["config", "--get", key]).current_dir(fx.p(dir));
            paddock_proc::clean_env(&mut git, &[]);
            let out = git
                .env("PATH", path)
                .env("HOME", fx.p("home"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        assert_eq!(
            (get("maintenance.auto"), get("gc.auto")),
            ("false".to_string(), "0".to_string()),
            "{dir} (PATH {path}): git would start background maintenance in the fixture's repositories"
        );
    }
}

/// `bounded.sh` with a fake clock: `SECONDS` is a plain variable that the fake `sleep` (the poll's wait) moves one second per call,
/// `pgrep` names a fixed process tree (100 -> 101 -> 102) and `kill` records whom it ends. Prints what the script under test did.
fn bounded_sh(body: &str) -> String {
    let script = format!(
        "unset SECONDS; SECONDS=0\nsleep() {{ SECONDS=$((SECONDS + 1)); }}\n. '{}'\n{body}",
        repo().join("conformance/ci/bounded.sh").display()
    );
    let fx = fixture();
    fx.stand_in("bin/pgrep")
        .when(&Case::new().has_arg("100"), Actions::new().stdout("101"))
        .when(&Case::new().has_arg("101"), Actions::new().stdout("102"))
        .install()
        .unwrap();
    let out = TestCommand::new("bash")
        .args(["-c", &script])
        .env("PATH", format!("{}:/usr/bin:/bin", fx.p("bin").display()))
        .env("SCRATCH", fx.p("work"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn bounded_sh_never_ends_a_phase_before_its_limit() {
    // `SECONDS` counts whole seconds: a phase that starts at 0.9 s reads 1 s elapsed at 1.0 s. Ending it at `elapsed >= limit` ended
    // phases of 0.2 to 1 s as "did not finish within 1 s" (measured: 9 of 20 phases of 0.5 s); `elapsed > limit` means more than
    // `limit` seconds really passed.
    let out = bounded_sh(
        "tool=t limit=3 hint=h scratch=\"$SCRATCH\" BOUNDED_SOFT=1\nhang() { exec /bin/sleep 30; }\nbounded hang hang; echo \"rc=$? ticks=$SECONDS\"",
    );
    assert!(
        out.ends_with("rc=124 ticks=4"),
        "the phase must outlive its limit (3) by the clock's whole second: {out}"
    );
}

#[test]
fn bounded_sh_counts_the_limit_from_the_clock_mark() {
    // The phase does work before its hang (real time, while the fake clock races ahead with every poll), then writes the clock mark
    // and hangs. A stale mark from before the phase is removed when the phase starts. The limit (3) counts from the mark: the phase is ended only after the mark, 4 ticks after it was seen. Without the
    // mark the limit would have ended the phase in its work, before the mark (the kept-clone parity failure under load).
    let out = bounded_sh(
        "tool=t limit=3 hint=h scratch=\"$SCRATCH\" BOUNDED_SOFT=1 clock_mark=\"$SCRATCH/mark\" clock_wait=100000000\n\
         echo stale > \"$SCRATCH/mark\"\n\
         hang() { /bin/sleep 0.5; echo hang > \"$SCRATCH/mark\"; exec /bin/sleep 30; }\n\
         bounded hang hang; rc=$?; [ \"$(cat \"$SCRATCH/mark\" 2>/dev/null)\" = hang ] && m=after-mark || m=before-mark\n\
         echo \"rc=$rc $m\"",
    );
    assert!(
        out.ends_with("rc=124 after-mark"),
        "the phase ends at its limit counted from the mark: {out}"
    );
    assert!(out.contains("'hang' did not finish within 3 s"), "{out}");
    // A mark that never appears: the phase is bounded by clock_wait, and the line names that bound.
    let out = bounded_sh(
        "tool=t limit=3 hint=h scratch=\"$SCRATCH\" BOUNDED_SOFT=1 clock_mark=\"$SCRATCH/mark\" clock_wait=5\n\
         hang() { exec /bin/sleep 30; }\nbounded hang hang; echo \"rc=$? ticks=$SECONDS\"",
    );
    assert!(
        out.ends_with("rc=124 ticks=6"),
        "without its mark the phase ends at clock_wait (5): {out}"
    );
    assert!(out.contains("'hang' did not finish within 5 s"), "{out}");
}

#[test]
fn bounded_sh_ends_a_process_tree_parent_first() {
    // Ending the children first let the phase's shell see its child killed and write bash's `Killed: 9` note into the phase's error
    // output, which then stood in the warning's `Last output` (seen under load: 3 of 180 runs of the hung-phase test).
    let out = bounded_sh("kill() { echo \"killed $2\"; }\nkill_tree 100");
    assert_eq!(out, "killed 100\nkilled 101\nkilled 102", "a parent is ended before its children");
}

// ---- boot-volume ----

/// What a Mac's `df`, `diskutil` and `getconf` answer, by folder: a path under `ext` is on the external volume `/Volumes/Ext Disk`, any
/// other on `/`. The programs are shims (the test never asks the machine it runs on); their answers are fixed by the fixture, not by the
/// environment, as the tool starts them with a cleared one.
struct Mac {
    /// `df` names no mount.
    no_mount: bool,
    /// `diskutil` fails.
    no_plist: bool,
    /// What `getconf DARWIN_USER_TEMP_DIR` prints (`<ROOT>` filled in); empty: it fails.
    getconf: &'static str,
    /// The program (`df`, `diskutil` or `getconf`) whose every call says `<name>: about to go` on stderr and is then killed by signal 9,
    /// as macOS killed stand-ins run through a fresh hard link (docs/lessons.md, 2026-12-06); empty: none.
    dies: &'static str,
}

const MAC: Mac = Mac {
    no_mount: false,
    no_plist: false,
    getconf: "<ROOT>/home/internal-temp/",
    dies: "",
};

fn boot_machine(fx: &Fx, mac: &Mac) {
    for d in ["ext/tmp", "home/internal-temp"] {
        std::fs::create_dir_all(fx.p(d)).unwrap();
    }
    let header = "Filesystem 512-blocks Used Available Capacity Mounted on";
    let df = |mount: &str| {
        let a = Actions::new().stdout(header);
        if mac.no_mount {
            a
        } else {
            a.stdout(&format!("/dev/disk9s1 100 1 99 1% {mount}"))
        }
    };
    fx.stand_in("bin/df")
        .answers(df("/"))
        .when(&Case::new().args_text_contains("/ext "), df("/Volumes/Ext Disk"))
        .when(&Case::new().args_text_contains("/ext/"), df("/Volumes/Ext Disk"))
        .install()
        .unwrap();
    let plist = |v: &str| {
        if mac.no_plist {
            return Actions::new().exit(1);
        }
        Actions::new()
            .stdout("<dict>")
            .stdout("\t<key>Internal</key>")
            .stdout(&format!("\t{v}"))
            .stdout("</dict>")
    };
    fx.stand_in("bin/diskutil")
        .answers(plist("<true/>"))
        .when_arg_contains("Ext", plist("<false/>"))
        .install()
        .unwrap();
    let getconf = if mac.getconf.is_empty() {
        Actions::new().exit(1)
    } else {
        Actions::new().stdout(&fill(mac.getconf, fx))
    };
    fx.stand_in("bin/getconf").answers(getconf).install().unwrap();
    if !mac.dies.is_empty() {
        fx.stand_in(&format!("bin/{}", mac.dies))
            .answers(Actions::new().stderr(&format!("{}: about to go", mac.dies)).kills_itself())
            .install()
            .unwrap();
    }
}

fn boot(args: &[&'static str], extra: Vec<(&'static str, String)>) -> Step {
    let mut shell = vec!["conformance/ci/boot-volume.sh"];
    shell.extend_from_slice(args);
    let mut rust = vec!["boot-volume"];
    rust.extend_from_slice(args);
    Step {
        shell,
        shell_env: vec![],
        rust,
        env: extra,
        cwd: None,
    }
}

#[test]
fn boot_volume_says_which_volume_a_folder_is_on_and_where_the_boot_volumes_temp_folder_is() {
    let mac = |m: Mac| move |fx: &Fx| boot_machine(fx, &m);
    // `external`: by the exit code; a folder that is not made yet sits on the volume of its nearest parent.
    for (folder, code) in [
        ("<ROOT>/ext/tmp", 0),
        ("<ROOT>/home", 1),
        ("<ROOT>/ext/not/yet/made", 0),
        ("<ROOT>/home/not/yet/made", 1),
    ] {
        let seen = same(&mac(MAC), &boot(&["external", folder], vec![]));
        assert_eq!(seen.code, code, "{folder}: {seen:?}");
    }
    // `temp`: an internal folder stays (a trailing slash goes), an external one moves to the user's temp folder of the boot volume.
    let kept = same(&mac(MAC), &boot(&["temp", "<ROOT>/home/"], vec![]));
    assert_eq!(kept.stdout, "<ROOT>/home");
    let moved = same(&mac(MAC), &boot(&["temp", "<ROOT>/ext/tmp"], vec![]));
    assert!(moved.stdout.ends_with("\n<ROOT>/home/internal-temp"), "{moved:?}");
    assert!(
        moved
            .stdout
            .contains("boot-volume: using <ROOT>/home/internal-temp instead of <ROOT>/ext/tmp: "),
        "{moved:?}"
    );
    // No folder given: $TMPDIR.
    let from_env = same(&mac(MAC), &boot(&["temp"], vec![("TMPDIR", "<ROOT>/ext/tmp".into())]));
    assert!(from_env.stdout.ends_with("\n<ROOT>/home/internal-temp"), "{from_env:?}");
    // getconf fails, names a relative folder, a missing one, or an external one: the folder stays, with the warning.
    for getconf in ["", "relative", "<ROOT>/missing/", "<ROOT>/ext/tmp"] {
        let seen = same(&mac(Mac { getconf, ..MAC }), &boot(&["temp", "<ROOT>/ext/tmp"], vec![]));
        assert!(seen.stdout.ends_with("\n<ROOT>/ext/tmp"), "{getconf}: {seen:?}");
        assert!(
            seen.stdout.contains(
                "::warning::boot-volume: <ROOT>/ext/tmp is on an external volume and getconf DARWIN_USER_TEMP_DIR gave no internal folder ("
            ),
            "{getconf}: {seen:?}"
        );
    }
    // What cannot be judged is internal, with the reason on standard error; a failing diskutil is internal, and says how it ended.
    let nomount = same(&mac(Mac { no_mount: true, ..MAC }), &boot(&["external", "<ROOT>/ext/tmp"], vec![]));
    assert_eq!(nomount.code, 1);
    assert!(nomount.stdout.contains("df names no mount; treated as internal"), "{nomount:?}");
    let noplist = same(&mac(Mac { no_plist: true, ..MAC }), &boot(&["external", "<ROOT>/ext/tmp"], vec![]));
    assert_eq!(
        (noplist.code, noplist.stdout.as_str()),
        (1, "boot-volume: diskutil info -plist /Volumes/Ext Disk failed (exit 1)")
    );
}

#[test]
fn boot_volume_names_a_probe_that_dies_with_its_signal_and_its_last_words() {
    // ER-27: `df`, `diskutil` or `getconf` killed by signal 9 is named, the same way by the shell and the Rust command, before the
    // judgement that follows from it. The shell hid the status (`2>/dev/null`) and the Rust probe sent it to a sink, so a stand-in
    // killed under load read as "df names no mount" with no cause (2026-12-06).
    let mac = |m: Mac| move |fx: &Fx| boot_machine(fx, &m);
    for (dies, said) in [
        ("df", "boot-volume: df -P <ROOT>/ext/tmp failed (signal 9): df: about to go"),
        (
            "diskutil",
            "boot-volume: diskutil info -plist /Volumes/Ext Disk failed (signal 9): diskutil: about to go",
        ),
        (
            "getconf",
            "boot-volume: getconf DARWIN_USER_TEMP_DIR failed (signal 9): getconf: about to go",
        ),
    ] {
        let seen = same(&mac(Mac { dies, ..MAC }), &boot(&["temp", "<ROOT>/ext/tmp"], vec![]));
        assert!(seen.stdout.lines().any(|l| l == said), "{dies}: {seen:?}");
        assert!(seen.stdout.ends_with("\n<ROOT>/ext/tmp"), "{dies}: the folder stays: {seen:?}");
    }
}

// ---- guardian-as-user ----

/// A `crates` folder with a `cargo` that archives the unit tests, builds the stand-in and runs nextest, and a private temp folder.
/// `proc_exit` is what `cargo nextest run` exits with; a failing one leaves the guardian's log, as the real tests do.
fn guardian_machine(fx: &Fx, proc_exit: i32) {
    std::fs::create_dir_all(fx.p("tmp")).unwrap();
    std::fs::create_dir_all(fx.p("crates")).unwrap();
    open_to_the_test_user(fx);
    // `cargo build` of the test kit's stand-in (the step builds it before it drops to the test user, ci.yml 8359) answers with
    // cargo's artifact line; the nextest archive and the nextest run are the other two calls. All are recorded in `calls`, as `shim` does.
    let calls = || Actions::new().appends_with(&fx.p("calls").display().to_string(), "{name} {args} token={env:GITHUB_TOKEN}\n");
    let stand_in = fx.p("crates/target/debug/paddock-stand-in").display().to_string();
    let run = calls().stdout_with("nextest tests: {args}");
    let run = if proc_exit == 0 {
        run
    } else {
        run.writes_with("{env:PADDOCK_PROC_GUARDIAN_LOG}", "guardian said no\n")
            .exit(proc_exit)
    };
    fx.stand_in("bin/cargo")
        .when_args(
            &["build"],
            calls().stdout(&format!(
                "{{\"reason\":\"compiler-artifact\",\"target\":{{\"name\":\"paddock-stand-in\"}},\"executable\":\"{stand_in}\"}}"
            )),
        )
        .when_args(&["nextest", "run"], run)
        .answers(calls().stderr("   Archiving 4 binaries"))
        .install()
        .unwrap();
}

/// Whether this test process is root (`id -u`; the step then takes its `setpriv` path). No `unsafe` in tests.
fn running_as_root() -> bool {
    TestCommand::new("id")
        .arg("-u")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
        .unwrap_or(false)
}

/// As root the step drops to the test user (uid 65534 by default) through `setpriv`, and its stand-in cargo must then append to
/// `<ROOT>/calls`: open the fixture (its folder, the calls file and the working folders) to every user. A user's own fixture is left as is.
fn open_to_the_test_user(fx: &Fx) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if !running_as_root() {
            return;
        }
        std::fs::write(fx.p("calls"), "").unwrap();
        for (rel, mode) in [
            ("", 0o777),
            ("calls", 0o666),
            ("tmp", 0o777),
            ("crates", 0o777),
            ("bin", 0o755),
            ("home", 0o755),
        ] {
            std::fs::set_permissions(fx.p(rel), std::fs::Permissions::from_mode(mode)).unwrap();
        }
    }
    #[cfg(not(unix))]
    let _ = fx;
}

fn guardian() -> Step {
    Step {
        shell: vec!["conformance/ci/guardian-as-user.sh"],
        shell_env: vec![],
        rust: vec!["guardian-as-user"],
        // The summary file is read as `github-path` so the comparison sees it.
        env: vec![
            ("TMPDIR", "<ROOT>/tmp".into()),
            ("GITHUB_STEP_SUMMARY", "<ROOT>/github-path".into()),
        ],
        cwd: Some("crates"),
    }
}

/// The Rust command alone on a fixture (the checks of its own output).
fn guardian_rust(setup: &dyn Fn(&Fx)) -> Seen {
    let fx = fixture();
    setup(&fx);
    run_one(&fx, &guardian(), true)
}

fn guardian_broken_build(fx: &Fx) {
    guardian_machine(fx, 0);
    fx.shim("cargo", |a| a.stderr("error[E0425]: nothing here").exit(101));
}

/// The script against the command on the same three fixtures. Linux only (ER-52): the script is for the Linux image (bash 5; bash before
/// 4.4, as macOS ships 3.2, fails `"${as_user[@]}"` of an empty array under `set -u`), so the test runs where the script runs: the
/// Linux leg of the `paddock-dev` job in `.gitea/workflows/ci.yml` (`runs-on: ${{ matrix.os }}` with the `paddock-ci` container) compiles
/// and runs this binary. It has no early return, so it can never pass unmeasured (ER-33).
#[cfg(target_os = "linux")]
#[test]
fn guardian_as_user_matches_the_shell() {
    same(&|fx| guardian_machine(fx, 0), &guardian());
    same(&|fx| guardian_machine(fx, 3), &guardian());
    same(&guardian_broken_build, &guardian());
}

/// Every duration the two sides print is masked: the guardian's failure line names its run time (`(exit 3, 1 s)`), and two runs of
/// one fixture can take 0 s and 1 s (the parity test above failed so in the CI image, 2026-11-25). Never a wall-time comparison (ER-12).
#[test]
fn norm_masks_the_run_time_in_the_guardians_failure_line() {
    let fx = fixture();
    let line = |secs: u32| format!("::error::guardian-as-user: `guardian::` failed as uid 1000 (exit 3, {secs} s): x --exact.");
    assert_eq!(norm(&line(0), &fx), norm(&line(1), &fx));
    assert_eq!(
        norm(&line(12), &fx),
        "::error::guardian-as-user: `guardian::` failed as uid 1000 (exit 3, N s): x --exact."
    );
}

#[test]
fn guardian_as_user_archives_the_unit_tests_and_runs_the_guardian_cases_under_nextest_as_the_calling_user() {
    // Run by a user, the tests run directly (no setpriv, no sudo, ER-14); run as root (CI's Linux image), the step drops to uid 65534
    // through setpriv and the fixture is opened to that user. Both paths are asserted where they can run.
    let seen = guardian_rust(&|fx| guardian_machine(fx, 0));
    assert_eq!(seen.code, 0, "{seen:?}");
    assert_eq!(
        seen.stdout.contains("Running as uid 65534: setpriv "),
        running_as_root(),
        "{seen:?}"
    );
    assert!(
        seen.stdout
            .contains("Archiving the tests of paddock-proc, paddock-chromium and paddock-run"),
        "{seen:?}"
    );
    assert!(seen.stdout.contains("nextest tests: nextest run --archive-file "), "{seen:?}");
    assert!(
        seen.stdout
            .contains(" --profile ci --no-tests=fail -E (package(paddock-proc) & test(guardian::))"),
        "{seen:?}"
    );
    assert!(seen.stdout.contains("launch::tests::a_browser_whose_owner_is_killed"), "{seen:?}");
    assert!(seen.stdout.contains("The guardian's acting tests passed as uid "), "{seen:?}");
    assert!(seen.github_path.contains("| `guardian::` | uid "), "{seen:?}");
    assert!(
        seen.calls
            .starts_with("cargo nextest archive --all-features -p paddock-proc -p paddock-chromium -p paddock-run --archive-file "),
        "{seen:?}"
    );
    // A failing test: its guardian log, one error line with the command, the summary row.
    let red = guardian_rust(&|fx| guardian_machine(fx, 3));
    assert_eq!(red.code, 1, "{red:?}");
    assert!(red.stdout.contains("The guardian's log:\nguardian said no"), "{red:?}");
    assert_eq!(red.stdout.lines().filter(|l| l.starts_with("::error::")).count(), 1, "{red:?}");
    assert!(
        red.stdout.contains("::error::guardian-as-user: `guardian::` failed as uid "),
        "{red:?}"
    );
    assert!(red.github_path.contains("failed (exit 3)"), "{red:?}");
    // A build that fails: its last lines, then one error line.
    let broken = guardian_rust(&guardian_broken_build);
    assert_eq!(broken.code, 1);
    assert!(broken.stdout.contains("error[E0425]: nothing here"), "{broken:?}");
    assert!(
        broken.stdout.contains("::error::guardian-as-user: cargo nextest archive failed"),
        "{broken:?}"
    );
}

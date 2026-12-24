//! Trial only, never lands: nextest's wrapper on the Windows runner. Usage: try <parts>, parts out of: basics cost runner hang look.
//! Run in the repository root; RUNNER_TEMP is the folder it works in.
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

fn say(s: impl AsRef<str>) {
    println!("TRY {}", s.as_ref());
}
/// Runs `c` and gives its exit code and everything it wrote.
fn run(c: &mut Command) -> (i32, String) {
    let o = c.output().unwrap_or_else(|e| panic!("{c:?}: {e}"));
    let text = [o.stdout, o.stderr].map(|b| String::from_utf8_lossy(&b).replace('\r', "")).concat();
    (o.status.code().unwrap_or(-999), text)
}
fn powershell(s: &str) -> String {
    run(Command::new("powershell").args(["-NoProfile", "-Command", s])).1
}
/// Processes whose program lies in this trial's folders (of any job): the only ones looked at.
fn ours() -> Vec<String> {
    let s = r#"Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -like "*watchtry*" -and $_.Name -ne "try.exe" } | ForEach-Object { "left: pid $($_.ProcessId) parent $($_.ParentProcessId) $($_.Name) started $($_.CreationDate.ToString('HH:mm:ss')) $($_.CommandLine)" }"#;
    powershell(s).lines().filter(|l| l.starts_with("left:")).map(|l| l.chars().take(260).collect()).collect()
}
/// Ends what this job's own fixture left: programs in this job's own trial folder only.
fn end_ours(t: &Path) {
    let dir = t.join("ws").display().to_string().replace('/', "\\");
    powershell(&format!(r#"Get-CimInstance Win32_Process | Where-Object {{ $_.ExecutablePath -like "{dir}\*" }} | ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }}"#));
}
fn now() -> String {
    let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() % 86400;
    format!("{:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
}
struct Try {
    root: PathBuf,
    t: PathBuf,
    out: PathBuf,
}
const ARMS: [&str; 5] = ["without", "big", "big-noexe", "small", "missing"];

fn main() {
    let parts: Vec<String> = std::env::args().skip(1).flat_map(|a| a.split_whitespace().map(String::from).collect::<Vec<_>>()).collect();
    let has = |p: &str| parts.iter().any(|x| x == p);
    if has("look") {
        let l = ours();
        say(format!("look {}: {} left", now(), l.len()));
        l.iter().for_each(|x| say(x));
        return;
    }
    let temp = PathBuf::from(std::env::var_os("RUNNER_TEMP").unwrap());
    let y = Try { root: std::env::current_dir().unwrap(), t: temp.join("watchtry"), out: temp.join("run-test-results") };
    fs::create_dir_all(&y.t).unwrap();
    fs::create_dir_all(&y.out).unwrap();
    say(format!("{}, cores {}", run(Command::new("cargo").args(["nextest", "--version"])).1.lines().next().unwrap_or(""), std::thread::available_parallelism().unwrap()));
    y.programs();
    if has("basics") || has("codes") || has("runner") || has("hang") {
        y.fixture();
    }
    if has("basics") || has("codes") {
        y.codes();
    }
    if has("basics") {
        y.in_the_job();
        y.ends();
    }
    if has("runner") {
        y.runner();
    }
    if has("hang") {
        y.hang();
    }
    if has("cost") {
        y.cost();
    }
    say("end");
}
fn size(p: &Path) -> u64 {
    fs::metadata(p).unwrap().len()
}
impl Try {
    /// The small program, the driver, and ./dev's own program with the lines of main-patch.rs in it (the source is put back at once).
    fn programs(&self) {
        let here = self.root.join(".gitea/watcher-try");
        for (src, exe) in [("watch.rs", "small.exe"), ("drive.rs", "drive.exe")] {
            let (code, text) = run(Command::new("rustc").current_dir(self.root.join("crates")).args(["-O", "-C", "linker=rust-lld.exe", "-C", "target-feature=+crt-static", "--edition", "2024"]).arg(here.join(src)).arg("-o").arg(self.t.join(exe)));
            assert!(code == 0, "{text}");
        }
        let main = self.root.join("tools/paddock-dev/src/main.rs");
        let before = fs::read_to_string(&main).unwrap();
        let at = "let argv: Vec<_> = std::env::args_os().collect();\n";
        assert!(before.matches(at).count() == 1);
        let patch = fs::read_to_string(here.join("main-patch.rs")).unwrap();
        fs::write(&main, before.replace(at, &format!("{at}{patch}"))).unwrap();
        let from = Instant::now();
        let r = run(Command::new("cargo").current_dir(self.root.join("tools/paddock-dev")).env("PADDOCK_DEV_HASH", "watchtry").args(["build", "--release", "--locked", "--quiet", "--config"]).arg(format!("build.target-dir='{}'", self.t.join("dev-target").display())));
        fs::write(&main, before).unwrap();
        assert!(r.0 == 0, "{}", r.1);
        fs::copy(self.t.join("dev-target/release/paddock-dev.exe"), self.t.join("big.exe")).unwrap();
        say(format!("./dev's program with the mode in it: built in {} s, {} bytes; the small one {} bytes", from.elapsed().as_secs(), size(&self.t.join("big.exe")), size(&self.t.join("small.exe"))));
    }
    fn ws(&self) -> PathBuf {
        self.t.join("ws")
    }
    /// A small workspace of its own with the tests of fixture.rs, and a settings file for each arm.
    fn fixture(&self) {
        let ws = self.ws();
        for d in ["src", ".run", ".run-small"] {
            fs::create_dir_all(ws.join(d)).unwrap();
        }
        fs::copy(self.t.join("big.exe"), ws.join(".run/test-watch.exe")).unwrap();
        fs::copy(self.t.join("small.exe"), ws.join(".run-small/test-watch.exe")).unwrap();
        fs::write(ws.join("Cargo.toml"), "[package]\nname = \"ws\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n").unwrap();
        fs::copy(self.root.join("rust-toolchain.toml"), ws.join("rust-toolchain.toml")).unwrap();
        let jobs: String = (1..=1000).map(|n| format!("#[test] fn job_{n}() {{ job(\"job_{n}\") }}\n")).collect();
        fs::write(ws.join("src/lib.rs"), fs::read_to_string(self.root.join(".gitea/watcher-try/fixture.rs")).unwrap() + &jobs).unwrap();
        for (arm, cmd) in ARMS.iter().zip(["", ".run/test-watch.exe", ".run/test-watch", ".run-small/test-watch.exe", ".run/not-there"]) {
            let mut s = String::from("experimental = [\"wrapper-scripts\"]\n[profile.default]\nfail-fast = false\nleak-timeout = { period = \"500ms\", result = \"pass\" }\nstatus-level = \"all\"\nfinal-status-level = \"none\"\nfailure-output = \"never\"\n[profile.default.junit]\npath = \"junit.xml\"\nstore-success-output = true\nstore-failure-output = true\n[profile.limit]\nslow-timeout = { period = \"8s\", terminate-after = 1 }\n");
            if !cmd.is_empty() {
                s += &format!("[scripts.wrapper.watch]\ncommand = {{ command-line = \"{cmd}\", relative-to = \"workspace-root\" }}\n");
                for p in ["default", "limit"] {
                    s += &format!("[[profile.{p}.scripts]]\nfilter = 'all()'\nrun-wrapper = 'watch'\n");
                }
            }
            fs::write(self.t.join(format!("{arm}.toml")), s).unwrap();
        }
        let (code, text) = self.nextest("without", "test(code_pass)", "files", &[]);
        assert!(code == 0, "{text}");
    }
    fn files(&self, name: &str) -> PathBuf {
        let d = self.t.join(name);
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }
    fn nextest(&self, arm: &str, filter: &str, files: &str, more: &[&str]) -> (i32, String) {
        let mut c = Command::new("cargo");
        c.current_dir(self.ws()).env("TRY_DIR", self.files(files)).args(["nextest", "run", "--color", "never", "-E", filter, "--config-file"]);
        run(c.arg(self.t.join(format!("{arm}.toml"))).args(more))
    }
    fn lines(&self, text: &str) {
        for l in text.lines().filter(|l| ["PASS [", "FAIL [", "LEAK [", "ABORT [", "Summary [", "error", "not found", "cannot find", "EXEC", "TIMEOUT ["].iter().any(|k| l.contains(k))) {
            say(format!("  {}", l.trim().chars().take(220).collect::<String>()));
        }
    }
    /// Exit codes and output of each kind of end, and whether nextest records the same as without the wrapper.
    fn codes(&self) {
        let junit = self.ws().join("target/nextest/default/junit.xml");
        let mut seen = BTreeMap::new();
        for arm in ARMS {
            let _ = fs::remove_file(&junit);
            let (code, text) = self.nextest(arm, "test(/^(code|seen)_/)", "files", &[]);
            say(format!("== codes and output, {arm}: nextest's exit code {code}"));
            self.lines(&text);
            fs::write(self.out.join(format!("basics-{arm}.log")), text).unwrap();
            seen.insert(arm, tests(&fs::read_to_string(&junit).unwrap_or_default()));
        }
        say("== does nextest record the same as without the wrapper?");
        for arm in &ARMS[1..4] {
            for (name, a) in &seen["without"] {
                let none = Seen::default();
                let b = seen[arm].get(name).unwrap_or(&none);
                say(format!("  {arm} {name}: {}; without: {}; with: {}", if a == b { "same" } else { "DIFFERENT" }, a.short(), b.short()));
                if a.out != b.out && a.out.len() < 50_000 {
                    let only = |x: &str, y: &str| x.lines().filter(|l| !y.lines().any(|m| m == *l)).collect::<Vec<_>>().join(" | ").chars().take(700).collect::<String>();
                    say(format!("    only without: {}", only(&a.out, &b.out)));
                    say(format!("    only with: {}", only(&b.out, &a.out)));
                }
            }
        }
    }
    /// nextest puts the program it started into a job object after the start. Is the test, which the wrapper starts, in it too?
    fn in_the_job(&self) {
        say("== is the test in nextest's job object (limit 0x800)? 1000 tests, three times");
        for i in 1..=3 {
            for arm in ["without", "big", "small"] {
                let (_, text) = self.nextest(arm, "test(/^job_/)", "files", &[]);
                let mut n: BTreeMap<String, u32> = BTreeMap::new();
                for f in fs::read_dir(self.t.join("files")).unwrap() {
                    *n.entry(fs::read_to_string(f.unwrap().path()).unwrap().trim().to_string()).or_default() += 1;
                }
                let s = text.lines().find(|l| l.contains("Summary [")).unwrap_or("no summary").trim();
                say(format!("  {arm} {i}: {s}; {n:?}"));
            }
        }
    }
    fn ends(&self) {
        say("== what ending a run leaves behind");
        let nextest = run(Command::new("where").arg("cargo-nextest")).1.lines().next().unwrap().to_string();
        for arm in ["without", "big", "small"] {
            for (how, test) in [("limit", "hang_plain"), ("ctrl-c", "hang_plain"), ("ctrl-c", "hang_that_ignores_ctrl_c"), ("kill", "hang_plain")] {
                let (files, note) = (self.files("files"), self.t.join("drive.txt"));
                let _ = fs::remove_file(&note);
                let (profile, act) = if how == "limit" { ("limit", "none") } else { ("default", how) };
                let mut c = Command::new(self.t.join("drive.exe"));
                c.current_dir(self.ws()).env("TRY_DIR", &files).env("DRIVE_OUT", &note).arg(act).arg(files.join("test.pid")).arg(files.join("child.pid")).arg("--").arg(&nextest);
                c.args(["nextest", "run", "--color", "never", "--profile", profile, "-E", &format!("test(={test})"), "--config-file"]).arg(self.t.join(format!("{arm}.toml")));
                // Into files, not pipes: what is left behind would hold a pipe open.
                let log = fs::File::create(self.out.join(format!("end-{arm}-{how}-{test}.log"))).unwrap();
                let s = c.stdout(log.try_clone().unwrap()).stderr(log).status().unwrap();
                std::thread::sleep(Duration::from_secs(1));
                let read = |p: PathBuf| fs::read_to_string(p).unwrap_or_else(|e| e.to_string());
                let left = ours();
                say(format!("  {arm}, {how}, {test}: driver {:?}, {}; test {}, its child {}; {} left", s.code(), read(note), read(files.join("test.pid")), read(files.join("child.pid")), left.len()));
                left.iter().for_each(|l| say(format!("    {l}")));
                end_ours(&self.t);
            }
        }
    }
    fn runner(&self) {
        for v in [".run/test-watch.exe".to_string(), self.ws().join(".run/test-watch.exe").display().to_string()] {
            say(format!("== cargo's runner setting: {v}"));
            let (code, text) = self.nextest("without", "test(/^(code|seen)_/)", "files", &["--config", &format!("target.x86_64-pc-windows-msvc.runner='{v}'")]);
            say(format!("  nextest's exit code {code}"));
            self.lines(&text);
        }
    }
    /// Hangs, so that the CI run can be cancelled; `look` in a later run says what is left. The tests end by themselves after 400 s.
    fn hang(&self) {
        let mut all = Vec::new();
        for arm in ["without", "big"] {
            let files = self.files(&format!("files-{arm}"));
            let log = fs::File::create(self.out.join(format!("hang-{arm}.log"))).unwrap();
            let c = Command::new("cargo").current_dir(self.ws()).env("TRY_DIR", &files).args(["nextest", "run", "-E", "test(=hang_plain)", "--config-file"]).arg(self.t.join(format!("{arm}.toml"))).stdout(log.try_clone().unwrap()).stderr(log).spawn().unwrap();
            all.push(c);
            let from = Instant::now();
            while !files.join("child.pid").exists() && from.elapsed() < Duration::from_secs(60) {
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        say(format!("hanging since {}, cancel this run now", now()));
        ours().iter().for_each(|l| say(l));
        for mut c in all {
            let _ = c.wait();
        }
        say("nobody cancelled");
    }
    /// The Windows leg of ci.yml's `crate` job, its test run of the whole workspace, in turn without the wrapper, with ./dev's and with the small one.
    fn cost(&self) {
        let crates = self.root.join("crates");
        let own = fs::read_to_string(crates.join(".config/nextest.toml")).unwrap();
        for (arm, dir) in [("without", ""), ("big", ".run"), ("small", ".run-small")] {
            let mut s = own.clone();
            if !dir.is_empty() {
                fs::create_dir_all(crates.join(dir)).unwrap();
                fs::copy(self.t.join(format!("{arm}.exe")), crates.join(dir).join("test-watch.exe")).unwrap();
                s = format!("experimental = [\"wrapper-scripts\"]\n{own}\n[scripts.wrapper.watch]\ncommand = {{ command-line = \"{dir}/test-watch\", relative-to = \"workspace-root\" }}\n[[profile.ci.scripts]]\nfilter = \"all()\"\nrun-wrapper = \"watch\"\n");
            }
            fs::write(self.t.join(format!("cost-{arm}.toml")), s).unwrap();
        }
        // The packages and the filter of the real job's leg (job 87922 of run 11868).
        let packages = fs::read_to_string(self.root.join(".gitea/watcher-try/packages.txt")).unwrap();
        let base = |more: &[&str]| {
            let mut c = Command::new("cargo");
            c.current_dir(&crates).args(["nextest", "run"]);
            packages.split_whitespace().for_each(|p| { c.args(["-p", p]); });
            c.args(["--all-features", "--profile", "ci", "--color", "never"]).args(more);
            c
        };
        let from = Instant::now();
        let (code, text) = run(&mut base(&["--no-run"]));
        let tail: Vec<_> = text.lines().rev().take(3).collect();
        say(format!("compiled in {} s, exit {code}: {tail:?}", from.elapsed().as_secs()));
        assert!(code == 0);
        let junit = crates.join("target/nextest/ci/junit.xml");
        // The first run gave each arm five times on a quiet runner. This one: one pair to warm up, four quiet pairs, then four pairs with
        // eight of the sixteen cores kept busy, as other jobs do at a landing.
        let rounds: [[&str; 2]; 9] = std::array::from_fn(|r| if r % 2 == 0 { ["without", "big"] } else { ["big", "without"] });
        let busy = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        for (r, arms) in rounds.iter().enumerate() {
            if r == 5 {
                busy.store(true, std::sync::atomic::Ordering::Relaxed);
                for _ in 0..8 {
                    let b = busy.clone();
                    std::thread::spawn(move || while b.load(std::sync::atomic::Ordering::Relaxed) { std::hint::spin_loop() });
                }
                say("== from here with eight cores kept busy");
            }
            for arm in arms {
                let _ = fs::remove_file(&junit);
                let load = powershell("(Get-CimInstance Win32_Processor | Measure-Object LoadPercentage -Average).Average").trim().to_string();
                let (at, from) = (now(), Instant::now());
                let mut c = base(&["-E", "not ((package(=paddock-service) & test(/^(?:resume_tests::|scenarios::)/)))", "--config-file"]);
                let (code, text) = run(c.arg(self.t.join(format!("cost-{arm}.toml"))));
                let ms = from.elapsed().as_millis();
                let x = fs::read_to_string(&junit).unwrap_or_default();
                let own: Vec<f64> = x.split("<testcase ").skip(1).filter_map(|t| t.split(" time=\"").nth(1)?.split('"').next()?.parse().ok()).collect();
                let s = text.lines().find(|l| l.contains("Summary [")).unwrap_or("no summary").trim();
                say(format!("cost round {r} {arm}: whole command {ms} ms, exit {code}, at {at}, CPU before {load} %; {s}; the tests' own times {:.1} s over {}", own.iter().sum::<f64>(), own.len()));
                let mut bad: Vec<_> = text.lines().map(str::trim).filter(|l| ["FAIL", "FLAKY", "LEAK", "TIMEOUT", "ABORT", "TRY "].iter().any(|k| l.starts_with(k)) && l.contains('[')).collect();
                bad.sort();
                bad.dedup();
                bad.iter().take(12).for_each(|l| say(format!("    {l}")));
                fs::write(self.out.join(format!("cost-{r}-{arm}.log")), &text).unwrap();
            }
        }
        busy.store(false, std::sync::atomic::Ordering::Relaxed);
        for d in [".run", ".run-small"] {
            let _ = fs::remove_dir_all(crates.join(d));
        }
    }
}
#[derive(PartialEq, Default)]
struct Seen {
    kind: String,
    out: String,
    err: String,
}
impl Seen {
    fn short(&self) -> String {
        let h = |s: &str| format!("{} chars {:08x}", s.len(), s.bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ u32::from(b)));
        format!("[{}] out {} err {}", self.kind, h(&self.out), h(&self.err))
    }
}
/// The tests of a JUnit file: how each ended and what it wrote, without the parts that differ from run to run.
fn tests(x: &str) -> BTreeMap<String, Seen> {
    let between = |s: &str, a: &str, b: &str| Some(s.split_once(a)?.1.split_once(b)?.0.to_string());
    let steady = |s: String| {
        s.lines().map(|l| {
            let l = l.split("; finished in ").next().unwrap();
            // The thread's id: "thread 'name' (123) panicked" and "... (123) has overflowed its stack", the quotes as XML has them.
            match (l.find("&apos; (").map(|a| a + 5).or(l.find("' (")), l.find(") panicked").or(l.find(") has overflowed"))) {
                (Some(a), Some(b)) if a < b => format!("{}{}", &l[..a + 1], &l[b + 1..]),
                _ => l.to_string(),
            }
        }).collect::<Vec<_>>().join("\n")
    };
    x.split("<testcase ").skip(1).map(|t| {
        let t = t.split("</testcase>").next().unwrap();
        let kind = ["message", "type"].iter().filter_map(|k| between(t.split_once("<failure")?.1, &format!("{k}=\""), "\"").map(steady)).collect::<Vec<_>>().join(", ");
        (between(t, "name=\"", "\"").unwrap(), Seen { kind, out: steady(between(t, "<system-out>", "</system-out>").unwrap_or_default()), err: steady(between(t, "<system-err>", "</system-err>").unwrap_or_default()) })
    }).collect()
}

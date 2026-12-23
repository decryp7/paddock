//! Measuring only, never landed: does nextest start a program named in its settings around each test, on this system?
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::path::Path;
use std::process::{Command, Output};
use std::time::Instant;

const WATCH: &str = r#"
use std::io::Write;
fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(f) = std::env::var_os("WATCH_LOG") {
        let mut f = std::fs::File::options().append(true).create(true).open(f).unwrap();
        let _ = f.write_all(format!("{} {}\n", std::process::id(), args.len()).as_bytes());
    }
    let s = std::process::Command::new(&args[0]).args(&args[1..]).status().unwrap();
    std::process::exit(s.code().unwrap_or(99));
}
"#;

const TESTS: &str = r#"
#[test] fn says() { println!("to-stdout"); eprintln!("to-stderr"); }
#[test] fn exits() { std::process::exit(7); }
#[test] fn hangs() { std::fs::write(std::env::var_os("HANG_PID").unwrap(), std::process::id().to_string()).unwrap(); std::thread::sleep(std::time::Duration::from_secs(120)); }
"#;

fn nextest(ws: &Path, filter: &str, extra: &[(&str, &Path)]) -> Output {
    let mut c = Command::new("cargo");
    for (k, _) in std::env::vars_os() {
        let k = k.to_string_lossy().into_owned();
        if k.starts_with("NEXTEST") || (k.starts_with("CARGO") && k != "CARGO_HOME") {
            c.env_remove(k);
        }
    }
    c.current_dir(ws).envs(extra.iter().copied());
    c.args([
        "nextest",
        "run",
        "--offline",
        "--no-fail-fast",
        "--retries",
        "0",
        "--color",
        "never",
        "-E",
        filter,
    ]);
    c.output().unwrap()
}

fn show(what: &str, o: &Output) {
    println!("== {what}: {:?}", o.status.code());
    for l in String::from_utf8_lossy(&o.stderr)
        .lines()
        .chain(String::from_utf8_lossy(&o.stdout).lines())
    {
        println!("   {l}");
    }
}

#[test]
fn wrapper_try() {
    let d = tempfile::tempdir().unwrap();
    let (run, ws) = (d.path().join(".run"), d.path().join("tools/ws"));
    std::fs::create_dir_all(&run).unwrap();
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::create_dir_all(ws.join(".config")).unwrap();
    std::fs::write(d.path().join("w.rs"), WATCH).unwrap();
    let exe = run.join(format!("test-watch{}", std::env::consts::EXE_SUFFIX));
    assert!(
        Command::new("rustc")
            .arg("-O")
            .arg(d.path().join("w.rs"))
            .arg("-o")
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );
    std::fs::write(
        ws.join("Cargo.toml"),
        "[package]\nname = \"ws\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n",
    )
    .unwrap();
    let many: String = (0..200)
        .map(|n| format!("#[test] fn many_{n}() {{}}\n"))
        .collect();
    std::fs::write(ws.join("src/lib.rs"), format!("{TESTS}{many}")).unwrap();
    let config = |command: Option<&str>| {
        let base = "experimental = [\"wrapper-scripts\"]\n[profile.default]\nslow-timeout = { period = \"5s\", terminate-after = 1, grace-period = \"1s\" }\n";
        let wrap = command.map_or(String::new(), |c| {
            format!("[scripts.wrapper.watch]\ncommand = {{ command-line = \"{c}\", relative-to = \"workspace-root\" }}\n[[profile.default.scripts]]\nfilter = 'all()'\nrun-wrapper = 'watch'\n")
        });
        std::fs::write(ws.join(".config/nextest.toml"), format!("{base}{wrap}")).unwrap();
    };
    let log = d.path().join("watch.log");
    let count = || {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .lines()
            .count()
    };
    config(None);
    show("no wrapper, builds", &nextest(&ws, "test(says)", &[]));
    for name in ["../../.run/test-watch", "../../.run/test-watch.exe"] {
        config(Some(name));
        let before = count();
        show(
            name,
            &nextest(&ws, "test(says) or test(exits)", &[("WATCH_LOG", &log)]),
        );
        println!("   wrapper starts: {}", count() - before);
    }
    config(Some("../../.run/test-watch"));
    let pid = d.path().join("hang.pid");
    let from = Instant::now();
    show(
        "a test that hangs is ended",
        &nextest(&ws, "test(hangs)", &[("HANG_PID", &pid)]),
    );
    let id = std::fs::read_to_string(&pid).unwrap_or_default();
    println!(
        "   after {:.1} s, pid of the test {id:?}",
        from.elapsed().as_secs_f64()
    );
    let list = if cfg!(windows) {
        Command::new("tasklist")
            .args(["/FI", &format!("PID eq {id}"), "/NH"])
            .output()
    } else {
        Command::new("ps").args(["-p", &id]).output()
    };
    println!(
        "   still there? {}",
        String::from_utf8_lossy(&list.unwrap().stdout).trim()
    );
    for round in 0..3 {
        for (what, command) in [("without", None), ("with", Some("../../.run/test-watch"))] {
            config(command);
            let from = Instant::now();
            let o = nextest(&ws, "test(many_)", &[]);
            println!(
                "== 200 tests {what}, round {round}: {:.2} s, exit {:?}",
                from.elapsed().as_secs_f64(),
                o.status.code()
            );
        }
    }
    let one = |what: &str, exe: &Path, arg: &[&str]| {
        let mut ms: Vec<f64> = (0..40)
            .map(|_| {
                let from = Instant::now();
                Command::new(exe).args(arg).output().unwrap();
                from.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        ms.sort_by(f64::total_cmp);
        println!(
            "== one start of {what}: median {:.1} ms, slowest {:.1} ms",
            ms[20], ms[39]
        );
    };
    let me = std::env::current_exe().unwrap();
    let list = ["--list", "nothing_of_this_name"];
    one("a test program", &me, &list);
    let through: Vec<&str> = std::iter::once(me.to_str().unwrap()).chain(list).collect();
    one("the small wrapper around it", &exe, &through);
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dev = Command::new("bash")
        .arg("dev")
        .arg("--print-binary")
        .current_dir(&root)
        .output()
        .unwrap();
    let dev = String::from_utf8_lossy(&dev.stdout)
        .lines()
        .last()
        .unwrap_or("")
        .to_string();
    println!(
        "== ./dev's program: {dev:?}, {:?} bytes",
        std::fs::metadata(&dev).map(|m| m.len())
    );
    if Path::new(&dev).is_file() {
        one("./dev's program", Path::new(&dev), &["--version"]);
    }
}

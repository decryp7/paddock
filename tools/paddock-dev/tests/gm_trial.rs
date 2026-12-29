//! Trial 1709, never lands: which of the changes behind `crate::gm` does no test notice? Runs only in CI's Linux container.
use std::collections::{BTreeMap, BTreeSet};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn nextest(active: &str, filter: &str, extra: &[&str], limit: Duration) -> (Option<bool>, String, f64) {
    use std::os::unix::process::CommandExt;
    let log = format!("/tmp/gm-log-{}", active.replace('=', "-"));
    let out = std::fs::File::create(&log).unwrap();
    let mut c = Command::new("cargo");
    c.args([
        "nextest",
        "run",
        "--profile",
        "ci",
        "--locked",
        "--retries",
        "0",
        "--no-tests=pass",
        "--status-level",
        "fail",
    ])
    .args([
        "--final-status-level",
        "none",
        "--failure-output",
        "never",
        "--success-output",
        "never",
        "--color",
        "never",
    ])
    .args(extra)
    .args(["-E", filter])
    .env("GM_ACTIVE", active)
    .stdin(Stdio::null())
    .stdout(out.try_clone().unwrap())
    .stderr(out)
    .process_group(0);
    for (k, _) in std::env::vars() {
        if k.starts_with("NEXTEST") || k.contains("TOKEN") || k.contains("SECRET") || k.contains("PASSWORD") {
            c.env_remove(k);
        }
    }
    // A home of the trial's own, and nothing that names a folder kept for other jobs.
    let home = std::env::var("HOME").unwrap_or_default();
    let of = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| format!("{home}/{d}"));
    std::fs::create_dir_all("/tmp/gm-home").unwrap();
    c.env("CARGO_HOME", of("CARGO_HOME", ".cargo"))
        .env("RUSTUP_HOME", of("RUSTUP_HOME", ".rustup"))
        .env("HOME", "/tmp/gm-home");
    c.env_remove("PADDOCK_CI_LANE_ROOT").env_remove("SCCACHE_DIR");
    let t = Instant::now();
    let mut child = c.spawn().unwrap();
    let ok = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break match s.code() {
                Some(0) => Some(true),
                Some(100) => Some(false),
                _ => None,
            };
        }
        if t.elapsed() > limit {
            // The group of the program that this test started, and nothing else.
            Command::new("kill")
                .args(["-9", "--", &format!("-{}", child.id())])
                .status()
                .unwrap();
            child.wait().unwrap();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    (ok, std::fs::read_to_string(&log).unwrap_or_default(), t.elapsed().as_secs_f64())
}

fn failed(log: &str) -> BTreeSet<String> {
    let fail = |l: &str| ["FAIL", "TIMEOUT", "ABORT", "SIG"].iter().any(|w| l.trim_start().starts_with(w));
    log.lines()
        .filter(|l| fail(l))
        .filter_map(|l| l.split_whitespace().last())
        .map(str::to_string)
        .collect()
}

#[test]
fn guard_trial() {
    if !cfg!(target_os = "linux") || std::env::var("CI").is_err() {
        return;
    }
    let sites: Vec<serde_json::Value> = serde_json::from_str(include_str!("gm-sites.json")).unwrap();
    let dir = std::path::Path::new("/tmp/gm-reach");
    std::fs::create_dir_all(dir).unwrap();
    std::fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o777)).unwrap();
    std::fs::write(dir.join("on"), "").unwrap();
    let me = "not binary(gm_trial)";
    let (ok, log, whole) = nextest("0=", me, &["--no-fail-fast"], Duration::from_secs(1500));
    std::fs::remove_file(dir.join("on")).unwrap();
    let red = failed(&log);
    println!("GT base | {ok:?} | {whole:.0} s | red without a change: {red:?}");
    for l in log
        .lines()
        .filter(|l| l.contains("Summary") || l.contains("tests run") || l.starts_with("error"))
    {
        println!("GT base | {l}");
    }
    assert!(
        ok.is_some(),
        "the unchanged run did not work: {}",
        log.lines().rev().take(30).collect::<Vec<_>>().join(" / ")
    );
    let mut reach: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    for f in std::fs::read_dir(dir).unwrap() {
        for l in std::fs::read_to_string(f.unwrap().path()).unwrap().lines() {
            if let Some((id, t)) = l.split_once('\t') {
                reach.entry(id.parse().unwrap()).or_default().insert(t.to_string());
            }
        }
    }
    let none = BTreeSet::new();
    let mut work = Vec::new();
    for s in &sites {
        let id = s["id"].as_u64().unwrap() as usize;
        let kind = s["kind"].as_str().unwrap();
        let r = reach.get(&id).unwrap_or(&none);
        println!("GT reach | {id} | {kind} | {} | unknown {}", r.len(), r.contains("?"));
        if r.is_empty() || kind == "line" || kind == "arm" {
            continue;
        }
        let values: &[&str] = if kind.ends_with("-let") || kind == "call" || kind == "exit" || kind == "hand" {
            &["F"]
        } else {
            &["T", "F"]
        };
        work.extend(values.iter().map(|v| (id, *v)));
    }
    println!("GT work | {} changes to run", work.len());
    let next = AtomicUsize::new(0);
    let t = Instant::now();
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                while let Some((id, v)) = work.get(next.fetch_add(1, Ordering::SeqCst)) {
                    let tests: Vec<&String> = reach[id].iter().filter(|t| *t != "?" && !red.contains(*t)).collect();
                    let limit = Duration::from_secs(240);
                    let (mut result, mut by, mut secs) = ("UNNOTICED", String::new(), 0.0);
                    for some in tests.chunks(700) {
                        let filter = some.iter().map(|t| format!("test(={t})")).collect::<Vec<_>>().join(" | ");
                        let (ok, log, took) = nextest(&format!("{id}={v}"), &format!("({filter}) & {me}"), &["--max-fail=1"], limit);
                        secs += took;
                        match ok {
                            Some(true) => continue,
                            Some(false) => (result, by) = ("noticed", failed(&log).into_iter().next().unwrap_or_default()),
                            None => (result, by) = ("hang-or-error", log.lines().rev().take(3).collect::<Vec<_>>().join(" / ")),
                        }
                        break;
                    }
                    println!("GT run | {id} | {v} | {result} | {} tests | {secs:.1} s | {by}", tests.len());
                }
            });
        }
    });
    println!(
        "GT end | {} changes in {:.0} s, 4 at once; the unchanged run {whole:.0} s",
        work.len(),
        t.elapsed().as_secs_f64()
    );
}

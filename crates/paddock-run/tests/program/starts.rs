//! Measurement only, on a branch that never lands: how long the programs take to start on a runner, and which old variables a job sees.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;

/// What a compiler needs to be found; nothing else of the job.
const BUILD: [&str; 12] = [
    "PATH",
    "HOME",
    "USERPROFILE",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "SYSTEMROOT",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "PROGRAMDATA",
    "LOCALAPPDATA",
    "APPDATA",
    "COMSPEC",
];

fn one(program: &Path, args: &[&str]) -> f64 {
    let begun = Instant::now();
    let mut c = paddock_testkit::TestCommand::new(program);
    c.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    c.status().unwrap();
    begun.elapsed().as_secs_f64() * 1000.0
}

#[test]
fn measure_starts() {
    let mut names: Vec<String> = std::env::vars_os()
        .map(|(k, _)| k.to_string_lossy().into_owned())
        .filter(|k| {
            ["HEAVY", "PLOCK", "THROTTLE", "DEVKIT"]
                .iter()
                .any(|p| k.to_ascii_uppercase().starts_with(p))
        })
        .collect();
    names.sort();
    println!("MEASURED names {names:?}");
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let built =
        paddock_testkit::TestCommand::new(env!("CARGO"))
            .args([
                "build",
                "--release",
                "--locked",
                "-p",
                "paddock-run",
                "--bin",
                "run",
                "--target-dir",
            ])
            .arg(&target)
            .current_dir(root)
            .envs(std::env::vars_os().filter(|(k, _)| {
                BUILD.contains(&k.to_string_lossy().to_ascii_uppercase().as_str())
            }))
            .status()
            .unwrap();
    assert!(built.success());
    let exe = std::env::consts::EXE_SUFFIX;
    let small = target.join("release").join(format!("run{exe}"));
    // In a container the tool is only in the cache of the job's user.
    let cached = || {
        let homes = [
            std::env::var_os("HOME").map(PathBuf::from),
            Some(PathBuf::from("/root")),
        ];
        homes.into_iter().flatten().find_map(|home| {
            let all = std::fs::read_dir(home.join(".paddock-dev/bin")).ok()?;
            all.flatten()
                .flat_map(|e| [e.path().join("paddock-dev"), e.path()])
                .find(|p| p.is_file())
        })
    };
    let dev = std::env::var_os("PADDOCK_DEV")
        .map(PathBuf::from)
        .or_else(cached)
        .unwrap_or_else(|| {
            let listed = std::fs::read_dir("/root/.paddock-dev/bin")
                .map(|d| d.flatten().map(|e| e.path()).collect::<Vec<_>>());
            panic!("no tool: {listed:?}")
        });
    let place = |from: &Path, sub: &str, name: &str| {
        let d = dir.path().join(sub);
        std::fs::create_dir_all(&d).unwrap();
        let to = d.join(format!("{name}{exe}"));
        std::fs::copy(from, &to).unwrap();
        to
    };
    let mb = |p: &Path| std::fs::metadata(p).unwrap().len() as f64 / 1e6;
    println!(
        "MEASURED size dev {:.1} MB, small {:.1} MB",
        mb(&dev),
        mb(&small)
    );
    for (what, from) in [("dev", &dev), ("small", &small)] {
        let first: Vec<String> = (0..5)
            .map(|n| {
                one(
                    &place(from, &format!("cold-{what}-{n}"), "run"),
                    &["--version"],
                )
            })
            .map(|ms| format!("{ms:.1}"))
            .collect();
        println!("MEASURED first start of a new copy, {what}: {first:?} ms");
    }
    let system = if cfg!(windows) { "whoami" } else { "true" };
    let all: Vec<(&str, PathBuf, Vec<&str>)> = vec![
        (
            "dev by its name",
            place(&dev, "warm-dev", "run"),
            vec!["--version"],
        ),
        (
            "small",
            place(&small, "warm-small", "run"),
            vec!["--version"],
        ),
        (
            "dev --version",
            place(&dev, "warm-own", "paddock-dev"),
            vec!["--version"],
        ),
        ("a system program", PathBuf::from(system), vec![]),
    ];
    let mut took = vec![Vec::new(); all.len()];
    for round in 0..152 {
        for (n, (_, p, a)) in all.iter().enumerate() {
            let ms = one(p, a);
            if round > 1 {
                took[n].push(ms);
            }
        }
    }
    for ((what, ..), mut t) in all.iter().zip(took) {
        t.sort_by(f64::total_cmp);
        println!(
            "MEASURED warm {what}: median {:.2} ms, 90 % {:.2} ms",
            t[75], t[134]
        );
    }
    for turn in 0..3 {
        for (what, p, a) in &all {
            let left = AtomicU32::new(700);
            let begun = Instant::now();
            std::thread::scope(|s| {
                for _ in 0..14 {
                    s.spawn(|| {
                        while left
                            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                            .is_ok()
                        {
                            one(p, a);
                        }
                    });
                }
            });
            println!(
                "MEASURED 700 starts, 14 at once, turn {turn}, {what}: {:.2} s",
                begun.elapsed().as_secs_f64()
            );
        }
    }
}

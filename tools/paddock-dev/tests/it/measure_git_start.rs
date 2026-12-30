//! Measurement only (roadmap 1255), never lands: what one start of git costs, through the wrapper on `PATH` and without it.
use std::path::{Path, PathBuf};
use std::time::Instant;

fn times(program: &Path, args: &[&str]) -> Vec<f64> {
    let mut all: Vec<f64> = (0..100)
        .map(|_| {
            let began = Instant::now();
            let out = paddock_proc::command(program).args(args).output().unwrap();
            assert!(out.status.success(), "{out:?}");
            began.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    all.sort_by(f64::total_cmp);
    all
}

fn say(what: &str, t: &[f64]) {
    let mean = t.iter().sum::<f64>() / t.len() as f64;
    println!(
        "GITSTART {what}: min {:.1} median {:.1} p90 {:.1} max {:.1} mean {mean:.1} ms of {}",
        t[0],
        t[t.len() / 2],
        t[t.len() * 9 / 10],
        t[t.len() - 1],
        t.len()
    );
}

#[test]
fn what_one_git_start_costs() {
    let path = std::env::var_os("PATH").unwrap();
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    let mut found: Vec<PathBuf> = std::env::split_paths(&path).map(|d| d.join(name)).filter(|p| p.is_file()).collect();
    found.truncate(3);
    let first = found[0].clone();
    let root = first.parent().and_then(Path::parent).unwrap().to_path_buf();
    for direct in [root.join("mingw64/bin/git.exe"), root.join("cmd/git.exe"), root.join("bin/git.exe")] {
        if direct.is_file() && !found.contains(&direct) {
            found.push(direct);
        }
    }
    for round in 1..=2 {
        for g in &found {
            say(&format!("round {round} {} --version", g.display()), &times(g, &["--version"]));
        }
        if cfg!(windows) {
            say(&format!("round {round} cmd /c exit"), &times(Path::new("cmd.exe"), &["/c", "exit"]));
            say(&format!("round {round} hostname"), &times(Path::new("hostname.exe"), &[]));
        }
    }
}

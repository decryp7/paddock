//! A measurement of one day (branch `measure/windows-setup`), never landed: what a lock of Git's perl holds against, and what a start of
//! `git` costs on the Windows runner. Every test ends red on purpose, so that its report stands in the job's log.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// The Git these tests run under (the runner's kept copy) and the installed Git it was copied from.
fn gits() -> (PathBuf, PathBuf) {
    let out = paddock_proc::command("git").arg("--exec-path").output().unwrap();
    let exec = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let copy = exec.ancestors().nth(3).unwrap().to_path_buf();
    let owner = std::fs::read_to_string(copy.join("paddock-git-owner")).expect("the Git of this job is a private copy");
    let installed = owner.lines().find_map(|l| l.strip_prefix("installed=")).unwrap();
    (copy, PathBuf::from(installed))
}

/// Perl of `root`: takes the lock of `file` without waiting and says `free` or `busy`; with `hold` it keeps it until its input closes.
fn perl(root: &Path, file: &Path, mandatory: bool, hold: bool) -> std::process::Command {
    let mut c = paddock_proc::command(root.join("usr\\bin\\perl.exe"));
    c.args([
        "-MFcntl=:flock",
        "-e",
        "$|=1; open(my $f, '+>>', $ARGV[0]) or die qq(open: $!); if ($ARGV[1]) { fcntl($f, 0x99, 1) or die qq(fcntl: $!) } \
         print flock($f, LOCK_EX | LOCK_NB) ? qq(free\\n) : qq(busy ($!)\\n); <STDIN> if $ARGV[2];",
    ])
    .arg(file)
    .arg(if mandatory { "1" } else { "" })
    .arg(if hold { "1" } else { "" });
    c
}

#[test]
fn a_lock_of_gits_perl_against_another_copy_of_git() {
    let (copy, installed) = gits();
    let d = tempfile::tempdir().unwrap();
    let mut report = String::new();
    for mandatory in [false, true] {
        for round in 0..5 {
            let file = d.path().join(format!("lock-{mandatory}-{round}"));
            let mut holder = perl(&copy, &file, mandatory, true)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut held = String::new();
            BufReader::new(holder.stdout.take().unwrap()).read_line(&mut held).unwrap();
            let ask = |root: &Path| {
                let o = perl(root, &file, mandatory, false).output().unwrap();
                format!(
                    "{}{}",
                    String::from_utf8_lossy(&o.stdout).trim(),
                    String::from_utf8_lossy(&o.stderr).trim()
                )
            };
            let (same, other) = (ask(&copy), ask(&installed));
            holder.stdin.take().unwrap().write_all(b"\n").unwrap();
            holder.wait().unwrap();
            report += &format!(
                "MEASURED mandatory={mandatory} round={round} holder={} same-copy={same} other-copy={other} after-the-holder={}\n",
                held.trim(),
                ask(&installed)
            );
        }
    }
    let t = Instant::now();
    for _ in 0..5 {
        paddock_proc::command("powershell")
            .args(["-NoProfile", "-Command", "exit 0"])
            .output()
            .unwrap();
    }
    panic!("report\n{report}MEASURED powershell start {} ms\n", t.elapsed().as_millis() / 5);
}

/// Processor time so far in 100 ns: (the virus scanner's process, the `System` process, the machine's idle time over all processors).
fn counters() -> String {
    let o = paddock_proc::command("powershell")
        .args([
            "-NoProfile",
            "-Command",
            "$p = Get-CimInstance Win32_PerfRawData_PerfProc_Process; \
             $m = ($p | Where-Object Name -like 'MsMpEng*').PercentProcessorTime; $s = ($p | Where-Object Name -eq 'System').PercentProcessorTime; \
             $c = Get-CimInstance Win32_PerfRawData_PerfOS_Processor -Filter \"Name='_Total'\"; \
             Write-Output \"$m $s $($c.PercentProcessorTime) $($c.Timestamp_Sys100NS)\"",
        ])
        .output()
        .unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout).trim(),
        String::from_utf8_lossy(&o.stderr).trim()
    )
}

fn storm(program: &Path, args: &[&str], threads: usize) -> String {
    let (n, us, longest) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    let (before, start) = (counters(), Instant::now());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                while start.elapsed() < Duration::from_secs(6) {
                    let t = Instant::now();
                    assert!(paddock_proc::command(program).args(args).output().unwrap().status.success());
                    let e = t.elapsed().as_micros() as u64;
                    n.fetch_add(1, Ordering::Relaxed);
                    us.fetch_add(e, Ordering::Relaxed);
                    longest.fetch_max(e, Ordering::Relaxed);
                }
            });
        }
    });
    let (wall, after) = (start.elapsed().as_secs_f64(), counters());
    let (n, us) = (n.into_inner(), us.into_inner());
    format!(
        "threads={threads} starts={n} per_second={:.1} mean_ms={:.1} longest_ms={} counters-before=[{before}] counters-after=[{after}]",
        n as f64 / wall,
        us as f64 / n as f64 / 1000.0,
        longest.into_inner() / 1000
    )
}

#[test]
fn what_a_start_costs_alone_and_beside_others() {
    let (copy, installed) = gits();
    let d = tempfile::tempdir().unwrap();
    let mut report = String::new();
    let cmd = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32\\cmd.exe");
    let programs: [(&str, PathBuf, &[&str]); 5] = [
        ("cmd", cmd, &["/d", "/c", "exit 0"]),
        ("copy-mingw64", copy.join("mingw64\\bin\\git.exe"), &["--version"]),
        ("copy-bin-wrapper", copy.join("bin\\git.exe"), &["--version"]),
        ("installed-mingw64", installed.join("mingw64\\bin\\git.exe"), &["--version"]),
        ("copy-usr-bin-true", copy.join("usr\\bin\\true.exe"), &[]),
    ];
    for (name, program, args) in &programs {
        for threads in [1, 4, 16] {
            report += &format!("MEASURED start {name} {}\n", storm(program, args, threads));
        }
    }
    // Real work: a small repository of its own per start.
    let git = copy.join("mingw64\\bin\\git.exe");
    let next = AtomicU64::new(0);
    for threads in [1usize, 4, 16] {
        let (n, start) = (AtomicU64::new(0), Instant::now());
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    while start.elapsed() < Duration::from_secs(6) {
                        let at = d.path().join(next.fetch_add(1, Ordering::Relaxed).to_string());
                        assert!(
                            paddock_proc::command(&git)
                                .args(["init", "-q"])
                                .arg(&at)
                                .output()
                                .unwrap()
                                .status
                                .success()
                        );
                        n.fetch_add(1, Ordering::Relaxed);
                    }
                });
            }
        });
        report += &format!(
            "MEASURED git-init threads={threads} per_second={:.1}\n",
            n.into_inner() as f64 / start.elapsed().as_secs_f64()
        );
    }
    let first = paddock_proc::command("where").arg("git").output().unwrap();
    let first = String::from_utf8_lossy(&first.stdout).lines().next().unwrap_or("").to_string();
    let rest = Path::new(&first).strip_prefix(&copy).map(|p| p.display().to_string());
    panic!("report\n{report}MEASURED the first git on PATH, inside the copy: {rest:?}\n");
}

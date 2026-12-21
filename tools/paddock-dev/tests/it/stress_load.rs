//! `./dev ci stress-load` as a real process with a stand-in `cargo` on its PATH (decision 851, ADR 0119): the job's credentials reach
//! none of the commands it starts, and ending the command by SIGKILL ends the load and the stress run it started.
// windows-twin: none: the stand-in cargo is a shell script. On Windows the scope's kill-on-close job is paddock-proc's own test, and every
// run of the command prints `stress-load: scope: ...` (processes started, ended by the scope, guarded), so the Windows control run's job log
// shows the scope ending there.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_testkit::TestCommand;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;

/// A folder with a stand-in `cargo` (a shell script whose body is `body`) and a workspace folder; returns (bin folder, root).
fn fixture(dir: &Path, body: &str) -> (PathBuf, PathBuf) {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let cargo = bin.join("cargo");
    std::fs::write(&cargo, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
    let root = dir.join("repo");
    std::fs::create_dir_all(root.join("ws")).unwrap();
    (bin, root)
}

fn stress_load(bin: &Path, root: &Path, out: &Path, load: &str) -> TestCommand {
    // The stand-in first, then the system folders its shell script uses (sh, env, sleep, mv): no inherited PATH (ER-14).
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let mut c = crate::dev_bin::command();
    c.args([
        "ci",
        "stress-load",
        "--workspace",
        "ws",
        "--filter",
        "test(=a::b)",
        "--stress",
        "2",
        "--load",
        load,
        "--output",
    ])
    .arg(out)
    .arg("--root")
    .arg(root)
    .env("PATH", path)
    .env("PADDOCK_DEV_TOKEN", "secret-dev")
    .env("BUILD_INPUTS_TOKEN", "secret-build")
    .env("ACTIONS_RUNTIME_TOKEN", "secret-runtime");
    c
}

/// A stand-in whose three kinds of call (`--no-run` build, `--stress-count`, a load pass) each write their environment to a file; the load
/// prints a started suite and works a while.
fn recording(dir: &Path) -> String {
    format!(
        "case \" $* \" in\n\
         *\" --no-run \"*) env > {d}/env-build; exit 0;;\n\
         *\" list \"*) exit 0;;\n\
         *\" --stress-count \"*) env > {d}/env-stress; i=0; while [ ! -f {d}/env-load ] && [ $i -lt 300 ]; do i=$((i+1)); sleep 0.1; done; sleep 0.7; exit 0;;\n\
         *) env > {d}/env-load.tmp; mv {d}/env-load.tmp {d}/env-load; echo '     Starting 4 tests across 1 binary'; \
            n=0; while [ $n -lt 300 ]; do n=$((n+1)); echo \"        PASS [   0.001s] ($n/300) pkg::bin t$n\"; sleep 0.1; done; sleep 60;;\n\
         esac",
        d = dir.display()
    )
}

/// Positive control inside: the stand-in's own environment holds the three names when it is given them, so an absent name is the command's doing.
#[test]
fn none_of_the_jobs_credentials_reaches_the_build_the_load_or_the_stress_run() {
    let d = tempfile::tempdir().unwrap();
    let (bin, root) = fixture(d.path(), &recording(d.path()));
    let out = d.path().join("results");
    let o = stress_load(&bin, &root, &out, "1").output().unwrap();
    let said = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success(), "{said}\n{}", String::from_utf8_lossy(&o.stderr));
    assert!(said.contains("stress-load: load running: yes"), "{said}");
    for kind in ["build", "load", "stress"] {
        let env = std::fs::read_to_string(d.path().join(format!("env-{kind}"))).unwrap();
        assert!(env.contains("PATH="), "the {kind} stand-in wrote its environment: {env}");
        for name in paddock_dev::ci_run::JOB_ENV_DROPPED {
            assert!(!env.contains(&format!("{name}=")), "{name} reached the {kind} command");
        }
    }
    // The control: the same names are in the environment this test gave the command, so the check above can fail.
    let mut probe = TestCommand::new("sh");
    probe.args(["-c", "env"]).env("PADDOCK_DEV_TOKEN", "x");
    assert!(String::from_utf8_lossy(&probe.output().unwrap().stdout).contains("PADDOCK_DEV_TOKEN="));
}

fn gone(pid: &str) -> bool {
    !TestCommand::new("kill")
        .args(["-0", pid])
        .stderr(Stdio::null())
        .output()
        .unwrap()
        .status
        .success()
}

/// SIGKILL of the command (what a runner's cancel does) must not leave the load or the stress run behind: the stress run of 400
/// iterations used to finish 17 s after a SIGTERM.
#[test]
fn killing_stress_load_ends_the_load_and_the_stress_run_it_started() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path().display();
    let body = format!(
        "case \" $* \" in\n\
         *\" --no-run \"*) exit 0;;\n\
         *\" list \"*) exit 0;;\n\
         *\" --stress-count \"*) echo $$ > {dir}/stress.pid; sleep 300;;\n\
         *) echo $$ > {dir}/load.pid; echo '     Starting 4 tests across 1 binary'; echo '        PASS [   0.001s] (1/4) pkg::bin t1'; i=0; while [ $i -lt 200000 ]; do i=$((i+1)); done; sleep 300;;\n\
         esac"
    );
    let (bin, root) = fixture(d.path(), &body);
    let out = d.path().join("results");
    let mut child = stress_load(&bin, &root, &out, "1")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid_of = |f: &str| {
        std::fs::read_to_string(d.path().join(f))
            .ok()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
    };
    let (load, stress) = (
        paddock_testkit::poll_for(paddock_testkit::HANG_GUARD, || pid_of("load.pid")).expect("the load started"),
        paddock_testkit::poll_for(paddock_testkit::HANG_GUARD, || pid_of("stress.pid")).expect("the stress run started"),
    );
    assert!(!gone(&load) && !gone(&stress), "both run before the kill");
    child.kill().unwrap();
    let _ = child.wait();
    for (what, pid) in [("load", &load), ("stress run", &stress)] {
        paddock_testkit::wait_until(&format!("the {what} of a killed stress-load is gone"), || gone(pid));
    }
}

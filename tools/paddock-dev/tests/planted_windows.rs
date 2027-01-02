//! Proof for roadmap 2062, never lands: does each check of the code for Windows see a fault that only Windows' code has? Run together with
//! `./dev ci run-test --workspace tools/paddock-dev`, on Linux and on Windows. Each test starts tests/planted.sh, which looks without the fault
//! first (green), plants it, wants the red with the fault's name, and puts the file back.
#![cfg(not(target_os = "macos"))]
#![allow(clippy::unwrap_used)]

fn planted(case: &str) {
    assert!(
        std::env::var_os("GITHUB_ACTIONS").is_some(),
        "it changes files of the tree, so it runs only in a job of CI"
    );
    // One at a time for each workspace: these cases share a copy of the tree and its build folder.
    let group = if case == "programs" {
        "dyno"
    } else {
        case.rsplit('-').next().unwrap()
    };
    let temp = std::env::var_os("RUNNER_TEMP").unwrap();
    let lock = std::fs::File::create(std::path::Path::new(&temp).join(format!("planted-{group}.lock"))).unwrap();
    #[allow(clippy::disallowed_methods, reason = "a proof that never lands; the job ends with the test")]
    lock.lock().unwrap();
    // Not `Command::new("bash")`: on Windows that can be the one of WSL (run 7880). The script prints its system first.
    let ended = paddock_proc::command("bash")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/planted.sh"))
        .arg(case)
        .arg(env!("CARGO_BIN_EXE_paddock-dev"))
        .status()
        .unwrap();
    assert!(ended.success(), "see the lines RESULT above");
}

/// Run 14340: `dyno-platform` compiles with the features of its tests and not without. Only the look at the programs alone may go red.
#[test]
fn build_the_programs_alone() {
    planted("programs");
}

#[test]
fn build_clippy_of_the_tool() {
    planted("clippy-tool");
}

#[test]
fn build_clippy_of_the_kit() {
    planted("clippy-kit");
}

#[test]
fn build_clippy_of_the_crates() {
    planted("clippy-crates");
}

#[test]
fn build_clippy_of_dyno() {
    planted("clippy-dyno");
}

#[test]
fn build_the_look_by_type_at_the_tool() {
    planted("look-tool");
}

#[test]
fn build_the_look_by_type_at_the_kit() {
    planted("look-kit");
}

#[test]
fn build_the_look_by_type_at_the_crates() {
    planted("look-crates");
}

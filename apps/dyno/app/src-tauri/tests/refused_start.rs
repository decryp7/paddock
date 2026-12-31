//! The program itself in a data folder that it refuses. Only on Linux, and without a display: elsewhere it says why in a window.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

use dyno_core::names;
use paddock_testkit::TestCommand;
use std::os::unix::fs::PermissionsExt;

/// Whoever starts Dyno from a script sees by the exit code that it was the folder, and the folder stays as it was.
#[test]
fn a_refused_folder_ends_the_program_with_its_own_exit_code() {
    let tmp = paddock_testkit::private_tempdir().unwrap();
    let data = tmp.path().join("data");
    std::fs::create_dir(&data).unwrap();
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o777)).unwrap();
    // It gets no variable of a display from this.
    let out = TestCommand::new(env!("CARGO_BIN_EXE_paddock-dyno"))
        .env(names::DATA_VARIABLE, &data)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(dyno_agent::cli::EXIT_DATA_FOLDER_REFUSED), "{said}");
    assert!(said.contains(names::NAME) && said.contains("chmod go-w"), "{said}");
    assert_eq!(std::fs::read_dir(&data).unwrap().count(), 0, "nothing was written");
}

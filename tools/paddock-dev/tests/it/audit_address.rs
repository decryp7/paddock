//! `./dev audit` as the workflows start it: the address of the advisory list comes from the environment of the program itself.
#![allow(clippy::unwrap_used)]
use crate::dev_bin;

/// Both commands, enforced, with an address that is refused before any git or cargo-deny starts, so that nothing asks a server.
#[test]
fn both_commands_read_the_address_of_the_list_from_their_own_environment() {
    let repo = tempfile::tempdir().unwrap();
    for (name, text) in [
        ("Cargo.toml", "[workspace]\n"),
        ("Cargo.lock", "version = 4\n"),
        ("deny.toml", "[advisories]\n"),
        ("scripts/npm-audit-allow.json", r#"{"allow":[]}"#),
    ] {
        let file = repo.path().join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    // per-item: two git calls that make the repository
    for args in [&["init", "-q", "-b", "main"][..], &["add", "-A"]] {
        let git = paddock_testkit::TestCommand::new("git")
            .arg("-C")
            .arg(repo.path())
            .args(args)
            .output()
            .unwrap();
        assert!(git.status.success(), "{git:?}");
    }
    // per-item: the two commands
    for command in ["nightly", "compare"] {
        let out = dev_bin::command()
            .args(["audit", command, "--enforce", "--root"])
            .arg(repo.path())
            .env("PADDOCK_ADVISORY_DB_URL", "no address")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert_eq!(out.status.code(), Some(6), "{command}: {out:?}");
        assert!(text.contains("PADDOCK_ADVISORY_DB_URL is no address"), "{command}: {text}");
    }
}

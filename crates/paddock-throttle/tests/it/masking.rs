//! What a command line and a text look like once they are kept, and the reader of cargo's build folder.
use crate::helpers::*;
use paddock_throttle::mask::Secrets;
use paddock_throttle::safe::Argv;
use std::fs;

fn args(v: &[&str]) -> String {
    Secrets::default()
        .command(&Argv::new(v.iter().copied()))
        .to_string()
}

#[test]
fn masking_more_shapes() {
    // a key ending in a colon, or holding a colon, hides the next word
    assert_eq!(
        args(&["npm", "config", "set", "//reg/:_authToken", "abc123"]),
        "npm config *** *** ***"
    );
    assert_eq!(
        args(&["git", "X-Api-Key:", "k", "next"]),
        "git X-Api-Key: *** next"
    );
    assert_eq!(
        args(&["sshpass", "-p", "hunter2", "ssh", "host"]),
        "sshpass -p *** *** ***"
    );
    assert_eq!(args(&["sshpass", "-pSECRET", "ssh"]), "sshpass -p*** ***");
    assert_eq!(
        args(&["git", "--pw", "hunter2", "--passphrase", "p2"]),
        "git --pw *** --passphrase ***"
    );
    for tok in [
        "ghp_abcdefghijklmnopqrstuvwxyz0123456789",
        "gho_abcdefghijklmnopqrstuvwxyz0123456789",
        "github_pat_11ABCDEFG0abcdefghijklmnopqrstuvwxyz",
        concat!("glpat", "-abcdefghijklmnopqrst"),
        "xoxb-123456789012-abcdefghij",
        "xoxp-123456789012-abcdefghij",
        "AKIAIOSFODNN7EXAMPLE",
        "ASIAIOSFODNN7EXAMPLE",
        "sk-abcdefghijklmnopqrstuvwxyz012345",
        concat!("sk_", "live_abcdefghijklmnopqrstuvwx"),
    ] {
        assert_eq!(args(&["git", tok]), "git ***", "{tok}");
        assert_eq!(
            args(&["git", &format!("--opt={tok}")]),
            "git --opt=***",
            "{tok}"
        );
        assert_eq!(
            args(&["git", &format!("https://h/p/{tok}/x")]),
            "git https://h/p/***/x",
            "{tok}"
        );
    }
    // not tokens: short, or a different word
    assert_eq!(
        args(&[
            "cargo",
            "build",
            "-p",
            "skeleton",
            "AKIAshort",
            "ghp_short",
            "sk-x"
        ]),
        "cargo build -p skeleton AKIAshort ghp_short sk-x"
    );
}

#[test]
fn masking_free_text() {
    let t = "error: token=SUPERSECRET42 failed\nAuthorization: Bearer abcdef\nplain line\n//reg/:_authToken abc123\nghp_abcdefghijklmnopqrstuvwxyz0123456789";
    let m = Secrets::default().text(t).to_string();
    for leak in ["SUPERSECRET42", "abcdef", "abc123", "ghp_abcdef"] {
        assert!(!m.contains(leak), "{leak} leaked: {m}");
    }
    assert!(
        m.contains("plain line") && m.contains("token=***") && m.lines().count() == 5,
        "{m}"
    );
}

#[test]
fn guard_config_reader() {
    use paddock_throttle::guard::{config_target_dirs, target_dir_in};
    assert_eq!(
        target_dir_in("[build]\njobs = 2\ntarget-dir = \"/x/y\" # c\n").as_deref(),
        Some("/x/y")
    );
    assert_eq!(
        target_dir_in("build.target-dir = 'rel'\n").as_deref(),
        Some("rel")
    );
    assert_eq!(target_dir_in("[net]\ntarget-dir = \"no\"\n"), None);
    assert_eq!(
        target_dir_in("[build]\n[other]\ntarget-dir = \"no\"\n"),
        None
    );
    let rig = Rig::new();
    let proj = rig.root().join("a/b");
    fs::create_dir_all(rig.root().join("a/.cargo")).unwrap();
    fs::create_dir_all(&proj).unwrap();
    fs::write(
        rig.root().join("a/.cargo/config.toml"),
        "[build]\ntarget-dir = \"out\"\n",
    )
    .unwrap();
    let found = config_target_dirs(&proj, None);
    assert_eq!(
        found,
        vec![
            rig.root()
                .join("a")
                .join("out")
                .to_string_lossy()
                .into_owned()
        ]
    );
}

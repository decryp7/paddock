//! For a measurement only, never to land: `locks raise` does by itself what a person did by hand in 9635b8bf9b (roadmap 1856).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::process::Command;

const RAISES: [(&str, &str); 3] = [("zbus@5.19.2", "5.19.3"), ("zbus@6.10.0", "6.12.0"), ("zgvariant", "2.1.0")];

fn run(c: &mut Command) -> Option<i32> {
    let out = c.output().unwrap();
    println!(
        "{c:?}\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    out.status.code()
}

#[test]
fn the_raise_of_1_january_by_the_command() {
    let root = crate::workflow_steps::root();
    let dir = tempfile::tempdir().unwrap();
    let (tar, tree) = (dir.path().join("t.tar"), dir.path().join("tree"));
    std::fs::create_dir(&tree).unwrap();
    let patch = dir.path().join("zbus.patch");
    std::fs::write(&patch, include_str!("measure_zbus.patch")).unwrap();
    let here = |args: &[&str]| {
        let mut git = Command::new("git");
        git.arg("-C")
            .arg(&tree)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args);
        run(&mut git)
    };
    assert_eq!(
        run(Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["archive", "-o"])
            .arg(&tar)
            .arg("HEAD")),
        Some(0)
    );
    assert_eq!(run(Command::new("tar").arg("-xf").arg(&tar).arg("-C").arg(&tree)), Some(0));
    assert_eq!(here(&["init", "-q"]), Some(0));
    assert_eq!(here(&["add", "-A"]), Some(0));
    assert_eq!(here(&["commit", "-q", "-m", "the state that a person made"]), Some(0));
    assert_eq!(here(&["apply", "-R", patch.to_str().unwrap()]), Some(0));
    // The control: without the patch the files are another state.
    assert_eq!(here(&["diff", "--quiet"]), Some(1));
    for (package, to) in RAISES {
        let mut dev = Command::new(crate::dev_bin::PATH);
        dev.current_dir(&tree)
            .args(["locks", "raise", package, "--to", to, "--root"])
            .arg(&tree);
        println!("MEASURED {package} to {to}: exit {:?}", run(&mut dev));
    }
    let files = [
        "apps/dyno/Cargo.lock",
        "apps/dyno/fuzz/Cargo.lock",
        "crates/Cargo.lock",
        "kit/Cargo.lock",
    ];
    let mut args = vec!["diff", "--exit-code", "--"];
    args.extend(files);
    let same = here(&args);
    here(&["diff", "--stat"]);
    assert_eq!(same, Some(0), "the four files are what the person made of them");
}

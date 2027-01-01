//! For a measurement only, never to land: what tag.yml does before an app's tag, in the container that it uses (roadmap 2027).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::process::Command;

fn run(c: &mut Command) -> (Option<i32>, String) {
    let out = c.output().unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    println!("{c:?}\n{said}");
    (out.status.code(), said)
}

#[test]
fn the_question_before_a_tag_in_an_unpacked_tree() {
    let root = crate::workflow_steps::root();
    let dir = tempfile::tempdir().unwrap();
    let (tar, tree) = (dir.path().join("t.tar"), dir.path().join("tree"));
    std::fs::create_dir(&tree).unwrap();
    let git = || Command::new("git");
    assert_eq!(
        run(git().arg("-C").arg(&root).args(["archive", "-o"]).arg(&tar).arg("HEAD")).0,
        Some(0)
    );
    assert_eq!(run(Command::new("tar").arg("-xf").arg(&tar).arg("-C").arg(&tree)).0, Some(0));
    assert_eq!(run(git().arg("-C").arg(&tree).args(["init", "-q"])).0, Some(0));
    for only in ["apps/dyno", "crates"] {
        let mut dev = Command::new(crate::dev_bin::PATH);
        dev.current_dir(&root)
            .args(["audit", "nightly", "--only", only, "--enforce", "--root"])
            .arg(&tree);
        let (code, said) = run(&mut dev);
        println!("MEASURED {only}: exit {code:?}");
        assert!(!said.contains("not measured") && !said.contains("NOT MEASURED"), "{said}");
        assert!(matches!(code, Some(0 | 5)), "{code:?}");
    }
    assert!(run(Command::new("cat").arg("/etc/os-release")).0 == Some(0));
}

//! The merge driver that the repository's `.gitattributes` gives each file where two branches add at one place. git itself is asked (ER-42), on
//! every system. What the drivers do is tested in `append_merge.rs`, `benchmarks_merge.rs` and `lists_merge.rs`, on Unix.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

/// `unspecified` when the file has none.
pub(crate) fn driver_of(file: &str) -> String {
    let root = crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let mut git = paddock_testkit::TestCommand::new("git");
    let out = git.args(["check-attr", "merge", "--", file]).current_dir(&root).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    text.rsplit(": ").next().unwrap().to_string()
}

#[test]
fn the_real_gitattributes_gives_each_file_its_driver() {
    for (file, driver) in [
        ("CHANGELOG.md", "append"),
        ("docs/rules.md", "append"),
        ("docs/benchmarks.md", "lessons"),
        ("tools/paddock-dev/layers.toml", "union"),
        ("conformance/tooling-files.json", "lists"),
        ("conformance/paddock.ci.json", "lists"),
        ("conformance/src/checks/index.mjs", "lists"),
        ("conformance/README.md", "lists"),
    ] {
        assert_eq!(driver_of(file), driver, "{file} must stand in .gitattributes with merge={driver}");
    }
    assert_eq!(driver_of("README.md"), "unspecified");
}

//! C169 (a file is written through `paddock_env::write_atomic`, never a hand-written temporary file and rename), ported from the
//! JavaScript host (decision 371): the Rust check against the JavaScript check's answers, on fixture trees and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};

#[test]
fn c169_a_temporary_name_renamed_by_hand_is_an_error_each_way_it_can_be_spelled() {
    let d = tree_of(&[
        (
            "crates/a/src/lib.rs",
            "fn a(tmp: &Path, to: &Path) {\n    std::fs::rename(&tmp, to).unwrap();\n    fs::rename(self.tmp, to).unwrap();\n    tokio::fs::rename(temp_file, to).await.unwrap();\n    rename(tmp_path, to).unwrap();\n    fs::rename(out_tmp, to).unwrap();\n    fs::rename(tmp2, to).unwrap();\n}\n",
        ),
        (
            "apps/x/src-tauri/src/save.rs",
            "pub fn s() { std::fs::rename( &self.tmp , dst).ok(); }\n",
        ),
    ]);
    hold("c169-bad", "C169", d.path());
}

#[test]
fn c169_other_names_waivers_tests_comments_strings_and_the_env_crate_are_not_flagged() {
    let d = tree_of(&[
        (
            "crates/a/src/lib.rs",
            "fn a(part: &Path, staging: &Path, to: &Path) {\n    fs::rename(part, to).unwrap();\n    fs::rename(staging, to).unwrap();\n    fs::rename(my.tmp, to).unwrap();\n    // fs::rename(tmp, to)\n    let s = \"fs::rename(tmp, to)\";\n    // conformance: write-atomic — a lock claim\n    fs::rename(tmp, to).unwrap();\n    fs::rename(tmp, to).unwrap(); // conformance: write-atomic — one writer per file\n    fs::rename(tmp, to).unwrap();\n    // conformance: write-atomic\n    fs::rename(tmp, to).unwrap();\n}\n#[cfg(test)]\nmod tests {\n    fn t() { fs::rename(tmp, to).unwrap(); }\n}\nfn after() { my_rename(tmp, to); }\n",
        ),
        ("crates/paddock-env/src/lib.rs", "fn w(tmp: &Path) { fs::rename(tmp, to); }\n"),
        ("crates/a/tests/it.rs", "fn t() { fs::rename(tmp, to); }\n"),
        ("crates/a/src/tests.rs", "fn t() { fs::rename(tmp, to); }\n"),
        ("crates/a/fixtures/x.rs", "fn t() { fs::rename(tmp, to); }\n"),
        ("crates/a/src/readme.md", "fs::rename(tmp, to)\n"),
    ]);
    hold("c169-good", "C169", d.path());
}

#[test]
fn live_c169_tree_run_is_sound() {
    live_tree_sound("C169");
}

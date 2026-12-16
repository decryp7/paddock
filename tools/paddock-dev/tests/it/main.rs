//! paddock-dev's integration tests, one binary (C37): the command line, the planner against its recorded answers, the
//! `inputs.txt` list, the slot commands with the real binary, the CI kit's job-isolation.sh over it and the `./dev` wrapper.
// `mod <name>;` for every file of tests/it/ (and every folder with a mod.rs), written by build.rs from the file names (user decision 417,
// ER-40): a new test file needs no line here and cannot be left out of the binary.
include!(concat!(env!("OUT_DIR"), "/it_mods.rs"));

/// The repository root, after checking that the tree around it is whole: the tests that read the repository fail with one
/// clear line in a sparse worktree (`sparse worktree: ...`), not with a missing file deep inside a test.
pub(crate) fn full_tree(root: &std::path::Path) -> std::path::PathBuf {
    if let Some(m) = paddock_dev::full_tree::sparse_problem(root) {
        panic!("{m}");
    }
    root.to_path_buf()
}

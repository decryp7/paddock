//! C172 (local gate code never starts a VM or a container), ported from the JavaScript host (decision 371): the Rust check against the
//! JavaScript check's answers on fixture trees (the cases of the retired `c172-no-local-vm.test.mjs`) and on this tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};
use paddock_dev::check::c172::local_vm_sites;

fn rs(t: &str) -> Vec<usize> {
    local_vm_sites(t, "tools/paddock-dev/src/pre_push/gates.rs")
}

#[test]
fn a_container_or_vm_tool_in_local_gate_code_is_flagged() {
    assert_eq!(rs("fn a() {\n    Command::new(\"docker\");\n}\n"), [2]);
    assert_eq!(
        rs("let g = gate(id, \"\", \"bash\", &[\"tools/linux-container.sh\", \"--id\"]);\n"),
        [1]
    );
    assert_eq!(rs("let p = \"/usr/local/bin/orbctl start\";\n"), [1]);
    assert_eq!(rs("let p = \"vmrun\";\n"), [1]);
    assert_eq!(local_vm_sites("set -e\ndocker run --rm x\n", "tools/githooks/pre-push"), [2]);
    assert_eq!(local_vm_sites("x; sudo docker ps\n", "tools/githooks/pre-push"), [1]);
}

#[test]
fn comments_tests_waivers_ci_only_code_and_look_alike_words_are_not_flagged() {
    assert!(rs("// docker is gone\n/// \"docker\"\n").is_empty());
    assert!(rs("fn a() {}\n#[cfg(test)]\nmod t { fn x() { f(\"docker\"); } }\n").is_empty());
    assert!(local_vm_sites("f(\"docker\");\n", "tools/paddock-dev/src/pre_push/tests.rs").is_empty());
    assert!(rs("// conformance: no-local-vm — a CI-only helper\nf(\"docker\");\n").is_empty());
    assert!(local_vm_sites("f(\"docker\");\n", "tools/paddock-dev/src/gates/ci.rs").is_empty());
    assert!(rs("f(\"dockerfile\");\nf(\"orbit\");\n").is_empty());
    assert!(local_vm_sites("echo docker\n# docker\n", "tools/githooks/pre-push").is_empty());
}

#[test]
fn developer_commands_shared_crates_and_app_scripts_are_in_scope() {
    let t = "let c = \"tools/linux-container.sh --id paddock\";\n";
    assert_eq!(local_vm_sites(t, "crates/paddock-testkit/src/golden.rs"), [1]);
    assert_eq!(local_vm_sites(t, "tools/paddock-dev/src/golden_cmd.rs"), [1]);
    assert!(local_vm_sites(t, "tools/paddock-dev/src/gates/ci.rs").is_empty());
    assert!(local_vm_sites(t, "tools/paddock-dev/src/ci_run/x.rs").is_empty());
    assert_eq!(
        local_vm_sites(
            "set -e\n\"$docker\" run x\ndocker run --rm x\n",
            "apps/dyno/scripts/linux-verify.sh"
        ),
        [3]
    );
}

#[test]
fn the_runner_reports_warnings_only() {
    hold(
        "c172-runner",
        "C172",
        tree_of(&[
            ("tools/paddock-dev/src/pre_push/gates.rs", "f(\"docker\");\n"),
            ("tools/paddock-dev/src/gates/ci.rs", "f(\"docker\");\n"),
            ("tools/githooks/pre-push", "set -e\ndocker run x\n"),
            ("apps/a/scripts/s.sh", "orb start\n"),
            (
                "crates/k/src/lib.rs",
                "// conformance: no-local-vm — the CI image\nlet d = \"podman\";\n",
            ),
            ("lefthook.yml", "pre-push:\n  run: nerdctl ps\n"),
            ("docs/x.md", "docker run\n"),
        ])
        .path(),
    );
}

#[cfg(unix)]
#[test]
fn a_file_in_scope_it_cannot_read_is_not_measured() {
    crate::ported::blind(
        "c172-blind",
        "C172",
        &[("tools/githooks/pre-push", "docker run x\n")],
        "tools/githooks/pre-push",
        "the JavaScript check passed over a file it could not read",
    );
}

#[test]
fn live_c172_tree_run_is_sound() {
    live_tree_sound("C172");
}

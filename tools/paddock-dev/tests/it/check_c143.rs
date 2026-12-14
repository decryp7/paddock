//! C143 (a spawned program is never a join with a relative first part), ported from the JavaScript host (decision 371): the Rust check
//! against the JavaScript check's answers on fixture trees (the cases of the retired `c143-spawn-joined-path.test.mjs`) and on this
//! working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, tree_of};
use paddock_dev::check::c143::joined_program_calls;

const HEAD: &str = "import { spawnSync, spawn, execFile, execFileSync, fork } from 'node:child_process';\nimport path, { join, resolve } from 'node:path';\n";

fn hits(body: &str) -> Vec<paddock_dev::check::c143::Hit> {
    joined_program_calls(&format!("{HEAD}{body}"))
}

#[test]
fn c143_bad_each_spawn_form_with_a_relative_join_as_the_program() {
    for body in [
        "spawnSync(join('.', 'dev'), ['x']);\n",
        "spawn(path.join('.', 'dev'));\n",
        "execFile(path.join('scripts', 'x.sh'), []);\n",
        "execFileSync(path.posix.join('..', 'dev'));\n",
        "fork(join('./tools', 'a.mjs'));\n",
        "cp.spawn(join('', 'dev'));\n",
    ] {
        assert_eq!(hits(body).len(), 1, "{body}");
    }
    assert_eq!(hits("spawnSync(\n  join(\n    '.',\n    'dev',\n  ),\n  [],\n);\n")[0].line, 3);
}

#[test]
fn c143_bad_a_variable_assigned_from_a_relative_join() {
    let found = hits("const dev = join('.', 'dev');\nspawnSync(dev, ['x']);\n");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].line, 4);
    assert!(found[0].message.contains("assigned on line 3"), "{}", found[0].message);
    assert_eq!(hits("let p = path.join('bin', 'x');\nspawn(p);\n").len(), 1);
}

#[test]
fn c143_good_resolve_absolute_parts_expressions_plain_strings_and_other_first_arguments() {
    for body in [
        "spawnSync(resolve('.', 'dev'), []);\n",
        "spawnSync(join('/usr', 'bin', 'x'), []);\n",
        "spawnSync(join('C:\\\\tools', 'x.exe'), []);\n",
        "spawnSync(join(root, 'dev'), []);\n",
        "spawnSync(join(__dirname, 'dev'), []);\n",
        "spawnSync('git', [join('.', 'x')]);\n",
        "spawnSync(process.execPath, [join('.', 'x.mjs')]);\n",
        "const dev = resolve('.', 'dev');\nspawnSync(dev, []);\n",
        "const dev = join(root, 'dev');\nspawnSync(dev, []);\n",
    ] {
        assert!(hits(body).is_empty(), "{body}");
    }
}

#[test]
fn c143_not_read_comments_strings_declarations_array_joins_and_files_without_child_process() {
    for body in [
        "// spawnSync(join('.', 'dev'));\n",
        "const s = \"spawnSync(join('.', 'dev'))\";\n",
        "function spawn(join) { return 1; }\n",
        "spawn(['.', 'dev'].join('/'));\n",
    ] {
        assert!(hits(body).is_empty(), "{body}");
    }
    assert!(
        joined_program_calls("spawnSync(join('.', 'dev'));\n").is_empty(),
        "no child_process in the file"
    );
}

#[test]
fn c143_a_word_before_the_name_is_not_a_call_and_a_later_call_on_the_line_is_still_read() {
    // `acp.spawn(` is no `cp.spawn(`, but its `.spawn(` is a call of its own; `xspawn(` is neither.
    assert_eq!(hits("acp.spawn(join('.', 'dev'));\n").len(), 1);
    assert!(hits("xspawn(join('.', 'dev'));\n").is_empty());
    assert!(hits("$spawn(join('.', 'dev'));\n").is_empty());
}

#[test]
fn c143_non_ascii_text_before_a_call_keeps_the_line_and_the_assignment_text() {
    let found = hits("const note = 'é😀';\nconst dev = join('.', 'dev');\nspawnSync(dev);\n");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].line, 5);
    assert!(found[0].message.contains("assigned on line 4"), "{}", found[0].message);
}

#[test]
fn c143_through_the_runner_findings_carry_file_and_line_and_non_sources_are_skipped() {
    let bad = format!("{HEAD}spawnSync(join('.', 'dev'));\n");
    let d = tree_of(&[
        ("scripts/a.mjs", &bad),
        ("docs/a.md", &bad),
        ("x/node_modules/b.mjs", &format!("{HEAD}spawn(join('.', 'x'));\n")),
        ("scripts/ok.ts", &format!("{HEAD}spawn(resolve('.', 'x'));\n")),
    ]);
    hold("c143-runner", "C143", d.path());
}

#[test]
fn live_c143_tree_run_is_sound() {
    live_tree_sound("C143");
}

/// ER-33: a source the check lists but cannot read. The JavaScript check skipped it (`!text`) and passed; the port reports "not measured".
#[cfg(unix)]
#[test]
fn c143_an_unreadable_source_is_not_measured_where_the_javascript_passed_over_it() {
    crate::ported::blind_unreadable(
        "c143-blind-source",
        "C143",
        &[("scripts/a.mjs", &format!("{HEAD}spawnSync(join('.', 'dev'));\n"))],
        "scripts/a.mjs",
        "JS: ctx.read is null, the file is skipped, clean",
    );
}

use super::{code_text, comment_only};

fn same(path: &str, a: &str, b: &str) -> bool {
    comment_only(path, a, b)
}

#[test]
fn a_shell_comment_or_blank_line_is_no_change() {
    let base = "#!/usr/bin/env bash\n# note\necho hi\n";
    assert!(same("a.sh", base, "#!/usr/bin/env bash\n# another note\n\necho hi # trailing\n"));
    assert!(same("a.sh", base, "#!/usr/bin/env bash\necho hi\n"), "a removed comment line");
}

#[test]
fn a_shell_code_change_is_a_change() {
    assert!(!same("a.sh", "echo hi\n", "echo ho\n"));
    assert!(!same("a.sh", "echo hi\n", "echo hi\necho more\n"));
    assert!(
        !same("a.sh", "#!/bin/bash\necho hi\n", "#!/bin/sh\necho hi\n"),
        "the shebang is code"
    );
}

#[test]
fn a_hash_in_a_shell_string_or_expansion_counts_as_code() {
    assert!(!same("a.sh", "echo \"a # one\"\n", "echo \"a # two\"\n"));
    assert!(!same("a.sh", "echo 'a # one'\n", "echo 'a # two'\n"));
    assert!(!same("a.sh", "echo $'a # one'\n", "echo $'a # two'\n"));
    assert!(!same("a.sh", "echo ${#v} a#b\n", "echo ${#w} a#b\n"));
    assert!(!same("a.sh", "echo a#b\n", "echo a#c\n"), "a hash inside a word starts no comment");
    assert!(!same("a.sh", "curl http://x/#one\n", "curl http://x/#two\n"));
}

#[test]
fn a_here_document_body_counts_as_code_blank_lines_and_hashes_included() {
    let a = "cat <<'EOT'\n# body one\n\nEOT\n";
    assert!(!same("a.sh", a, "cat <<'EOT'\n# body two\n\nEOT\n"));
    assert!(
        !same("a.sh", a, "cat <<'EOT'\n# body one\nEOT\n"),
        "a blank line in the body is data"
    );
    assert!(same("a.sh", a, "# before\ncat <<'EOT'\n# body one\n\nEOT\n# after\n"));
}

#[test]
fn a_blank_line_inside_a_multi_line_shell_string_counts() {
    assert!(!same("a.sh", "echo 'a\n\nb'\n", "echo 'a\nb'\n"));
}

#[test]
fn a_comment_or_blank_line_after_a_continuation_cannot_be_removed() {
    assert_eq!(code_text("a.sh", "cmd \\\n# note\n  arg\n"), None);
    assert_eq!(code_text("a.sh", "cmd \\\n\narg\n"), None);
    assert!(
        same("a.sh", "cmd \\\n  arg\n", "cmd \\\n  arg # note\n"),
        "a trailing comment after a continued line is removable"
    );
}

#[test]
fn an_escaped_trailing_space_is_not_trimmed() {
    assert!(!same("a.sh", "echo a\\ \n", "echo a\\\n"));
}

#[test]
fn shell_that_does_not_parse_is_changed() {
    assert!(!same("a.sh", "if then\n# a\n", "if then\n# b\n"));
}

#[test]
fn a_javascript_comment_or_blank_line_is_no_change() {
    let a = "#!/usr/bin/env node\n// one\nconst x = 1; /* two */\n\nconsole.log(x);\n";
    assert!(same(
        "a.mjs",
        a,
        "#!/usr/bin/env node\n// other\nconst x = 1;\nconsole.log(x); // note\n"
    ));
    assert!(same(
        "a.mjs",
        a,
        "#!/usr/bin/env node\n/**\n * jsdoc\n */\nconst x = 1;\nconsole.log(x);\n"
    ));
}

#[test]
fn a_javascript_code_change_is_a_change() {
    assert!(!same("a.mjs", "const x = 1;\n", "const x = 2;\n"));
    assert!(!same("a.mjs", "const x = 1;\n", "const x = 1;\nrun();\n"));
}

#[test]
fn comment_markers_inside_javascript_strings_templates_and_regexes_count_as_code() {
    assert!(!same("a.mjs", "const s = 'a // one';\n", "const s = 'a // two';\n"));
    assert!(!same("a.mjs", "const s = \"a /* one */\";\n", "const s = \"a /* two */\";\n"));
    assert!(!same("a.mjs", "const t = `a\n// one\n\nb`;\n", "const t = `a\n// two\n\nb`;\n"));
    assert!(
        !same("a.mjs", "const t = `a\n\nb`;\n", "const t = `a\nb`;\n"),
        "a blank line in a template is data"
    );
    assert!(!same("a.mjs", "const r = /a\\/\\/one/;\n", "const r = /a\\/\\/two/;\n"));
}

#[test]
fn a_block_comment_that_holds_a_line_break_keeps_one() {
    assert!(!same("a.mjs", "const a = 1\n+ 2;\n", "const a = 1 /* x */ + 2;\n"));
    assert!(same(
        "a.mjs",
        "run(); /* a\n b */ go();\n",
        "run(); /* other\n lines\n here */ go();\n"
    ));
}

#[test]
fn javascript_that_does_not_parse_is_changed() {
    assert!(!same("a.mjs", "const = ;\n// a\n", "const = ;\n// b\n"));
}

#[test]
fn a_language_without_a_reader_is_changed() {
    assert!(!same("a.ps1", "# a\nGet-Item x\n", "# b\nGet-Item x\n"));
    assert!(!same("a.py", "# a\nprint(1)\n", "# b\nprint(1)\n"));
    assert!(!same("a.json", "{}\n", "{ }\n"));
}

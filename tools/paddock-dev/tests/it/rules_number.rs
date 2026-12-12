//! `./dev rules number` (user decision 332): a fixture repository (`paddock_testkit::git_fixture`, rule 102) with two `NEW-` rules cited
//! in a doc, in code and in a Rust check's and a JavaScript check's rule field ends consistent and formatted; the numbers continue the
//! highest numbered rule; an `ADR NEW-<slug>`, a longer slug and a second run are left alone; two placeholders of one slug, a check
//! naming two new rules and a file that changed under the plan are refused. The C31 side (a hand edit is caught) is in
//! tests/it/check_c31.rs (`c31_a_citation_of_a_placeholder_is_fine_and_one_of_a_hand_numbered_rule_is_an_error`).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::rules_number::{RULES_FILE, apply, format_rust, plan, read_tree};
use paddock_testkit::TestCommand;
use paddock_testkit::git_fixture::{copy_tree, template};
use std::collections::BTreeMap;
use std::path::Path;

const RULES: &str = "# Rules\n\n1. **One.** First.\n2. **Two.** Second.\n\nNEW-alpha. **Alpha.** Cited as rule NEW-alpha.\nNEW-beta. **Beta.** Cited as rule NEW-beta.\n";
const DOC: &str = "See rule NEW-alpha and Rule NEW-beta.\nAn ADR NEW-alpha is an ADR, not a rule; rule NEW-alpha-longer is another slug.\n";
const CODE: &str = "//! Follows rule NEW-beta, and rule NEW-beta again.\nfn  helper( )  {  }\n";
const RUST_CHECK: &str = "/// The rule field: rule NEW-alpha until the train numbers it.\nconst RULE: u32 = 0;\nconst OTHER: u32 = 0;\n";
const JS_CHECK: &str = "export default {\n  id: 'C900',\n  rule: 0, // rule NEW-beta\n};\n";
const NUMBERED_CHECK: &str = "const RULE: u32 = 0;\n";

#[allow(clippy::disallowed_methods)]
fn git(dir: &Path, args: &[&str]) {
    let empty = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let out = TestCommand::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", empty)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .arg("-c")
        .arg("commit.gpgsign=false")
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn put(root: &Path, rel: &str, text: &str) {
    let to = root.join(rel);
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::write(to, text).unwrap();
}

/// A repository with the files above, copied for the test.
fn repo() -> tempfile::TempDir {
    let t = template("rules-number", include_str!("rules_number.rs"), |b, _| {
        git(b, &["init", "-q", "-b", "main"]);
        paddock_testkit::git_fixture::lf_only(b);
        put(b, RULES_FILE, RULES);
        put(b, "AGENTS.md", DOC);
        put(b, "crates/x/src/lib.rs", CODE);
        put(b, "tools/paddock-dev/src/check/c900.rs", RUST_CHECK);
        put(b, "tools/paddock-dev/src/check/c901.rs", NUMBERED_CHECK);
        put(b, "conformance/src/checks/C900-x.mjs", JS_CHECK);
        put(b, "Cargo.lock", "# a lock file names no rule: rule NEW-alpha\n");
        git(b, &["add", "--all"]);
        git(b, &["commit", "-q", "-m", "base"]);
    });
    let d = tempfile::tempdir().unwrap();
    copy_tree(&t, d.path());
    d
}

fn files(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(p, t)| (p.to_string(), t.to_string())).collect()
}

#[test]
fn two_new_rules_end_numbered_cited_and_formatted() {
    let d = repo();
    let before = read_tree(d.path()).unwrap();
    assert!(!before.contains_key("Cargo.lock"), "a lock file is not read");
    let p = plan(&before).unwrap();
    let numbers: Vec<(&str, u32)> = p.numbered.iter().map(|n| (n.slug.as_str(), n.number)).collect();
    assert_eq!(
        numbers,
        [("alpha", 3), ("beta", 4)],
        "they continue the highest numbered rule, in file order"
    );
    apply(d.path(), &before, &p).unwrap();
    format_rust(d.path(), &p).unwrap();
    let after = read_tree(d.path()).unwrap();
    assert!(
        after[RULES_FILE].contains("\n3. **Alpha.** Cited as rule 3.\n4. **Beta.** Cited as rule 4.\n"),
        "{}",
        after[RULES_FILE]
    );
    assert_eq!(
        after["AGENTS.md"], "See rule 3 and Rule 4.\nAn ADR NEW-alpha is an ADR, not a rule; rule NEW-alpha-longer is another slug.\n",
        "an ADR citation and a longer slug stay"
    );
    assert_eq!(
        after["crates/x/src/lib.rs"], "//! Follows rule 4, and rule 4 again.\nfn helper() {}\n",
        "cited and formatted"
    );
    assert_eq!(
        after["tools/paddock-dev/src/check/c900.rs"],
        "/// The rule field: rule 3 until the train numbers it.\nconst RULE: u32 = 3;\nconst OTHER: u32 = 0;\n",
        "the rule field of the check that names the slug; another constant stays"
    );
    assert_eq!(
        after["tools/paddock-dev/src/check/c901.rs"], NUMBERED_CHECK,
        "a check that names no new rule is untouched"
    );
    assert_eq!(
        after["conformance/src/checks/C900-x.mjs"],
        "export default {\n  id: 'C900',\n  rule: 4, // rule 4\n};\n"
    );
    assert_eq!(
        std::fs::read_to_string(d.path().join("Cargo.lock")).unwrap(),
        "# a lock file names no rule: rule NEW-alpha\n"
    );
    // Consistent: a second run has nothing to number, and no `rule NEW-alpha` or `rule NEW-beta` citation is left.
    assert_eq!(plan(&after).unwrap().numbered, []);
    assert!(!after.values().any(|t| t.contains("rule NEW-beta") || t.contains("rule NEW-alpha ")));
}

#[test]
fn what_it_cannot_rewrite_is_listed_and_bad_input_is_refused() {
    let p = plan(&files(&[
        (RULES_FILE, RULES),
        ("a.md", "The NEW-alpha rule, ADR NEW-beta.\nrule NEW-alpha.\n"),
    ]))
    .unwrap();
    assert_eq!(
        p.leftovers,
        ["a.md:1"],
        "a mention that is not `rule NEW-<slug>` stays and is listed; an ADR one is not"
    );
    assert_eq!(p.edits["a.md"], "The NEW-alpha rule, ADR NEW-beta.\nrule 3.\n");
    let twice = format!("{RULES}NEW-alpha. **Again.** x\n");
    assert!(plan(&files(&[(RULES_FILE, &twice)])).unwrap_err().contains("NEW-alpha"));
    let two = "/// rule NEW-alpha and rule NEW-beta\nconst RULE: u32 = 0;\n";
    let e = plan(&files(&[(RULES_FILE, RULES), ("tools/paddock-dev/src/check/c902.rs", two)])).unwrap_err();
    assert!(e.contains("c902.rs") && e.contains("more than one"), "{e}");
    assert_eq!(
        plan(&files(&[(RULES_FILE, "1. **One.** x\n")])).unwrap(),
        Default::default(),
        "nothing to number"
    );
    assert!(plan(&files(&[])).is_err(), "no rules file is an error, never a pass");
}

#[test]
fn a_file_that_changed_under_the_plan_stops_the_write() {
    let d = repo();
    let before = read_tree(d.path()).unwrap();
    let p = plan(&before).unwrap();
    put(d.path(), "AGENTS.md", "edited meanwhile\n");
    let e = apply(d.path(), &before, &p).unwrap_err();
    assert!(e.contains("AGENTS.md") && e.contains("nothing was written"), "{e}");
    assert_eq!(
        std::fs::read_to_string(d.path().join(RULES_FILE)).unwrap(),
        RULES,
        "no file was half written"
    );
}

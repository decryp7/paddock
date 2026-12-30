//! `./dev rules number` (user decision 332): a fixture repository (`paddock_testkit::git_fixture`, rule 102) with two `NEW-` rules cited
//! in a doc, in code and in a Rust check's and a JavaScript check's rule field ends consistent and formatted; the numbers continue the
//! highest numbered rule; an `ADR NEW-<slug>`, a longer slug and a second run are left alone; two placeholders of one slug, a check
//! naming two new rules and a file that changed under the plan are refused. The C31 side (a hand edit is caught) is in
//! tests/it/check_c31.rs (`c31_a_citation_of_a_placeholder_is_fine_and_one_of_a_hand_numbered_rule_is_an_error`).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::input_hash::Real;
use paddock_dev::rules_number::{RULES_FILE, apply, command, format_rust, number_tree, plan, read_tree, taken_numbers};
use paddock_testkit::TestCommand;
use paddock_testkit::git_fixture::{copy_tree, template_with};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const RULES: &str = "# Rules\n\n1. **One.** First.\n2. **Two.** Second.\n\nNEW-alpha. **Alpha.** Cited as rule NEW-alpha.\nNEW-beta. **Beta.** Cited as rule NEW-beta.\n";
const DOC: &str = "See rule NEW-alpha and Rule NEW-beta.\nAn ADR NEW-alpha is an ADR, not a rule; rule NEW-alpha-longer is another slug.\n";
const CODE: &str = "//! Follows rule NEW-beta, and rule NEW-beta again.\nfn  helper( )  {  }\n";
const RUST_CHECK: &str = "/// The rule field: rule NEW-alpha until the train numbers it.\nconst RULE: u32 = 0;\nconst OTHER: u32 = 0;\n";
const JS_CHECK: &str = "export default {\n  id: 'C900',\n  rule: 0, // rule NEW-beta\n};\n";
const NUMBERED_CHECK: &str = "const RULE: u32 = 0;\n";

fn git(dir: &Path, args: &[&str]) {
    let out = TestCommand::new("git")
        .current_dir(dir)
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
    let t = template_with("rules-number", include_str!("rules_number.rs"), &[RULES_FILE], |b, _, inputs| {
        let [rules_file] = *inputs else { unreachable!() };
        git(b, &["init", "-q", "-b", "main"]);
        paddock_testkit::git_fixture::lf_only(b);
        put(b, rules_file, RULES);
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

fn none() -> BTreeSet<u32> {
    BTreeSet::new()
}

fn files(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(p, t)| (p.to_string(), t.to_string())).collect()
}

#[test]
fn two_new_rules_end_numbered_cited_and_formatted() {
    let d = repo();
    let before = read_tree(d.path()).unwrap();
    assert!(!before.contains_key("Cargo.lock"), "a lock file is not read");
    let p = plan(&before, &none()).unwrap();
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
    assert_eq!(plan(&after, &none()).unwrap().numbered, []);
    assert!(!after.values().any(|t| t.contains("rule NEW-beta") || t.contains("rule NEW-alpha ")));
}

/// Each app's documents hold a copy of the rules with the mark of the text it was made from. A number makes every one outdated, and the
/// landing's push check refuses that, so the numbering writes them again.
#[test]
fn the_copies_of_the_rules_in_the_apps_are_in_order_after_a_numbering() {
    if !crate::check::has_node() {
        paddock_testkit::not_measured!("node is not installed", "install node, then run this test again");
    }
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let d = repo();
    for folder in ["conformance/bin", "conformance/src", "docs/blocks", "templates/repo"] {
        copy_tree(&from.join(folder), &d.path().join(folder));
    }
    let head = "# An app\n\n<!-- paddock:block rules rev=00000000 -->\nold\n<!-- /paddock:block rules -->\n";
    put(d.path(), "apps/an-app/AGENTS.md", head);
    put(d.path(), RULES_FILE, &RULES.replacen("# Rules\n", "# Rules\n\n## All\n", 1));
    git(d.path(), &["add", "--all"]);
    git(d.path(), &["commit", "-q", "-m", "an app"]);
    let origin = tempfile::tempdir().unwrap();
    git(origin.path(), &["init", "-q", "--bare", "-b", "main"]);
    git(d.path(), &["remote", "add", "origin", &origin.path().display().to_string()]);
    git(d.path(), &["push", "-q", "origin", "main"]);
    let in_order = || {
        let sync = [
            "conformance/bin/paddock-conformance.mjs",
            "sync",
            "--app",
            "an-app",
            "--root",
            "apps/an-app",
        ];
        let out = TestCommand::new("node")
            .current_dir(d.path())
            .args(sync)
            .args(["--paddock", ".", "--blocks-only"])
            .output()
            .unwrap();
        (
            out.status.code(),
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        )
    };
    let (code, said) = in_order();
    assert!(code == Some(1) && said.contains("block rules is outdated"), "{code:?} {said}");
    number_tree(&Real, d.path(), false).unwrap();
    let (code, said) = in_order();
    assert_eq!(code, Some(0), "{said}");
    let copy = std::fs::read_to_string(d.path().join("apps/an-app/AGENTS.md")).unwrap();
    assert!(copy.contains("\n3. **Alpha.** Cited as rule 3.\n"), "{copy}");
    // Stopped after the numbers, before the copies: the next run finds no new rule and still writes them.
    put(d.path(), "apps/an-app/AGENTS.md", head);
    command(Some(d.path().to_path_buf()), true, false).unwrap();
    assert_eq!(in_order().0, Some(1), "a dry run writes nothing");
    command(Some(d.path().to_path_buf()), false, false).unwrap();
    let (code, said) = in_order();
    assert_eq!(code, Some(0), "{said}");
}

#[test]
fn every_form_of_a_citation_is_replaced_an_adr_one_stays_and_bad_input_is_refused() {
    let p = plan(
        &files(&[
            (RULES_FILE, RULES),
            (
                "a.md",
                "The NEW-alpha rule (NEW-beta), ADR NEW-beta, `rule NEW-alpha`.\nrules NEW-alpha and NEW-beta.\n",
            ),
            ("b.toml", "why = \"rule NEW-beta\"\n"),
        ]),
        &none(),
    )
    .unwrap();
    assert_eq!(
        p.edits["a.md"], "The 3 rule (4), ADR NEW-beta, `rule 3`.\nrules 3 and 4.\n",
        "a bare mention and a rule form both take the number; an ADR one is not a rule"
    );
    assert_eq!(p.edits["b.toml"], "why = \"rule 4\"\n");
    let twice = format!("{RULES}NEW-alpha. **Again.** x\n");
    assert!(plan(&files(&[(RULES_FILE, &twice)]), &none()).unwrap_err().contains("NEW-alpha"));
    let two = "/// rule NEW-alpha and rule NEW-beta\nconst RULE: u32 = 0;\n";
    let e = plan(
        &files(&[(RULES_FILE, RULES), ("tools/paddock-dev/src/check/c902.rs", two)]),
        &none(),
    )
    .unwrap_err();
    assert!(e.contains("c902.rs") && e.contains("more than one"), "{e}");
    assert_eq!(
        plan(&files(&[(RULES_FILE, "1. **One.** x\n")]), &none()).unwrap(),
        Default::default(),
        "nothing to number"
    );
    assert!(plan(&files(&[]), &none()).is_err(), "no rules file is an error, never a pass");
}

#[test]
fn a_number_taken_on_another_branch_is_never_handed_out() {
    let taken: BTreeSet<u32> = [2, 3, 6].into();
    let p = plan(&files(&[(RULES_FILE, RULES), ("a.md", "rule NEW-alpha, rule NEW-beta\n")]), &taken).unwrap();
    let numbers: Vec<(&str, u32)> = p.numbered.iter().map(|n| (n.slug.as_str(), n.number)).collect();
    assert_eq!(
        numbers,
        [("alpha", 7), ("beta", 8)],
        "above the highest taken number, not the first gap"
    );
    assert_eq!(p.edits["a.md"], "rule 7, rule 8\n");
}

/// The numbers used on origin/main and on every other branch of origin are read with git, live, and nothing is written.
#[test]
fn the_taken_numbers_are_those_of_origin_main_and_of_every_open_origin_branch() {
    let origin = tempfile::tempdir().unwrap();
    git(origin.path(), &["init", "-q", "--bare", "-b", "main"]);
    let work = tempfile::tempdir().unwrap();
    git(work.path(), &["init", "-q", "-b", "main"]);
    git(work.path(), &["remote", "add", "origin", &origin.path().display().to_string()]);
    put(work.path(), RULES_FILE, "1. **One.** a\n2. **Two.** b\n");
    git(work.path(), &["add", "--all"]);
    git(work.path(), &["commit", "-q", "-m", "main"]);
    git(work.path(), &["push", "-q", "origin", "main"]);
    git(work.path(), &["checkout", "-q", "-b", "other"]);
    put(
        work.path(),
        RULES_FILE,
        "1. **One.** a\n2. **Two.** b\n9. **Nine.** c\nNEW-x. **X.** d\n",
    );
    git(work.path(), &["commit", "-q", "-am", "other"]);
    git(work.path(), &["push", "-q", "origin", "other"]);
    git(work.path(), &["checkout", "-q", "-b", "norules"]);
    git(work.path(), &["rm", "-q", RULES_FILE]);
    git(work.path(), &["commit", "-q", "-m", "no rules file"]);
    git(work.path(), &["push", "-q", "origin", "norules"]);
    // A clone that has fetched nothing: the branches are read from the remote as it is now.
    let clone = tempfile::tempdir().unwrap();
    git(clone.path(), &["init", "-q", "-b", "main"]);
    git(clone.path(), &["remote", "add", "origin", &origin.path().display().to_string()]);
    let taken = taken_numbers(&paddock_dev::input_hash::Real, clone.path()).unwrap();
    assert_eq!(
        taken,
        BTreeSet::from([1, 2, 9]),
        "a placeholder holds no number; a branch without the file holds none"
    );
}

/// The real git, which counts what it was asked for and what it answered.
#[derive(Default)]
struct Counted {
    starts: std::cell::Cell<usize>,
    bytes: std::cell::Cell<usize>,
}

impl paddock_dev::input_hash::Exec for Counted {
    fn run(&self, program: &str, args: &[&str], cwd: &Path, stdin: Option<&[u8]>) -> Result<String, paddock_cli::CliError> {
        let out = paddock_dev::input_hash::Real.run(program, args, cwd, stdin)?;
        self.starts.set(self.starts.get() + 1);
        self.bytes.set(self.bytes.get() + out.len());
        Ok(out)
    }
}

/// Hundreds of branches hold a few versions of the rules: each version is read once, whatever the number of branches. A version that can't be
/// read is not known, and never a branch that has no rules.
#[test]
fn each_version_of_the_rules_is_read_once_and_one_that_is_gone_is_not_known() {
    let origin = tempfile::tempdir().unwrap();
    git(origin.path(), &["init", "-q", "-b", "main"]);
    let long = "word ".repeat(20_000);
    let commit = |rules: &str| {
        put(origin.path(), RULES_FILE, rules);
        git(origin.path(), &["add", "--all"]);
        git(origin.path(), &["commit", "-q", "-m", "rules"]);
    };
    commit(&format!("1. **One.** {long}\n"));
    git(origin.path(), &["checkout", "-q", "-b", "other"]);
    commit(&format!("1. **One.** {long}\n9. **Nine.** c\n"));
    // Forty branches, each with a commit of its own and one of the two versions.
    let tips: String = (0..40)
        .map(|n| {
            let from = ["main", "other"][n % 2];
            format!("commit refs/heads/b{n}\ncommitter t <t@example.invalid> {n} +0000\ndata 1\nb\nfrom refs/heads/{from}\n\n")
        })
        .collect();
    let made = paddock_dev::input_hash::Exec::run(
        &paddock_dev::input_hash::Real,
        "git",
        &["fast-import", "--quiet"],
        origin.path(),
        Some(tips.as_bytes()),
    );
    made.unwrap();
    let clone = tempfile::tempdir().unwrap();
    git(clone.path(), &["init", "-q", "-b", "main"]);
    git(clone.path(), &["remote", "add", "origin", &origin.path().display().to_string()]);
    let asked = Counted::default();
    assert_eq!(taken_numbers(&asked, clone.path()).unwrap(), BTreeSet::from([1, 9]));
    let (starts, bytes) = (asked.starts.get(), asked.bytes.get());
    assert!(bytes < 3 * long.len(), "{bytes} bytes for two versions of {}", long.len());
    assert!(starts <= 5, "{starts} starts of git");

    /// The real git, whose texts get lost after it named their ids.
    struct Loses;
    impl paddock_dev::input_hash::Exec for Loses {
        fn run(&self, program: &str, args: &[&str], cwd: &Path, stdin: Option<&[u8]>) -> Result<String, paddock_cli::CliError> {
            let out = paddock_dev::input_hash::Real.run(program, args, cwd, stdin)?;
            let texts = args == ["cat-file", "--batch"];
            Ok(if texts { "0123 missing\n".into() } else { out })
        }
    }
    // Here all texts are gone, and the next guard refuses too. So only the words tell that the first one stood.
    let why = taken_numbers(&Loses, clone.path()).unwrap_err();
    assert!(why.contains("gave no text") && why.contains("not known"), "{why}");

    let version = |of: &str| {
        let id = paddock_dev::git_env::git()
            .current_dir(origin.path())
            .args(["rev-parse", &of])
            .output()
            .unwrap();
        String::from_utf8(id.stdout).unwrap().trim().to_string()
    };
    // The clone got few objects, so each has a file of its own. First the text of a version goes, then the folder that names it.
    for lost in [version(&format!("other:{RULES_FILE}")), version("other:docs")] {
        let object = clone.path().join(".git/objects").join(&lost[..2]).join(&lost[2..]);
        std::fs::remove_file(&object).unwrap();
        let why = taken_numbers(&asked, clone.path()).unwrap_err();
        assert!(why.contains(RULES_FILE) && why.contains("not known"), "{why}");
    }
}

#[test]
fn a_file_that_changed_under_the_plan_stops_the_write() {
    let d = repo();
    let before = read_tree(d.path()).unwrap();
    let p = plan(&before, &none()).unwrap();
    put(d.path(), "AGENTS.md", "edited meanwhile\n");
    let e = apply(d.path(), &before, &p).unwrap_err();
    assert!(e.contains("AGENTS.md") && e.contains("nothing was written"), "{e}");
    assert_eq!(
        std::fs::read_to_string(d.path().join(RULES_FILE)).unwrap(),
        RULES,
        "no file was half written"
    );
}

/// A file that can't be read may hold a new rule: the numbering stops. One that is deleted, or is no text, is passed over.
#[cfg(unix)]
#[test]
fn a_tracked_file_that_cannot_be_read_stops_the_numbering() {
    let d = repo();
    std::fs::write(d.path().join("AGENTS.md"), b"\xff\xfe rule NEW-alpha").unwrap();
    std::fs::remove_file(d.path().join("crates/x/src/lib.rs")).unwrap();
    let files = read_tree(d.path()).unwrap();
    assert!(!files.contains_key("AGENTS.md") && !files.contains_key("crates/x/src/lib.rs"));
    assert!(files.contains_key(RULES_FILE));
    // A link to itself: nobody can say what is there.
    let doc = d.path().join("AGENTS.md");
    std::fs::remove_file(&doc).unwrap();
    std::os::unix::fs::symlink(&doc, &doc).unwrap();
    let why = read_tree(d.path()).unwrap_err();
    assert!(why.contains("AGENTS.md cannot be read"), "{why}");
    // One that is there, and this user may not read it.
    if !paddock_testkit::file_rights_hold() {
        paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
    }
    std::fs::remove_file(&doc).unwrap();
    std::fs::write(&doc, "rule NEW-alpha").unwrap();
    std::fs::set_permissions(&doc, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
    let why = read_tree(d.path()).unwrap_err();
    assert!(why.contains("AGENTS.md cannot be read"), "{why}");
}

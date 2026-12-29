//! The user's approval of growth (ER-46) through the ONE reader every shrink-only list uses (`check::growth_approval`): per list (C139's
//! exception list, the allow-list reader C173 uses, C53's liveness baseline), growth with and without a matching `[[register_growth]]`
//! entry in docs/gates.toml, a digest mismatch, a line that is not the user's and a positive control (the finding is there before any
//! approval, and an approval of another check clears nothing). The digest is computed here by its definition, an oracle independent of the
//! reader's code. C155's own use is in `os_scoped.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::check::c173::ALLOW;
use paddock_dev::check::config::Config;
use paddock_dev::check::finding::{BaseFinding, Finding, Severity};
use paddock_dev::check::{RunOptions, registry, run_checks};
use paddock_testkit::git_fixture;
use sha2::{Digest, Sha256};
use std::path::Path;
use tempfile::TempDir;

fn write(root: &Path, rel: &str, text: &str) {
    let to = root.join(rel);
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::write(to, text).unwrap();
}

fn git(root: &Path, args: &[&str]) {
    let out = paddock_dev::git_env::git()
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// A repository whose merge base `main` holds `base` and whose `topic` commit holds `now` (files as (path, text)). `name` is its
/// template's: one fixed name for each list, so a changed list evicts its old template and never another list's.
fn repo(name: &str, base: &[(&str, &str)], now: &[(&str, &str)]) -> TempDir {
    // Built once per machine and recipe (rule 102, ER-20). The inputs are the count of `base`'s files, then each file's path and text,
    // `base` first.
    let count = base.len().to_string();
    let mut inputs = vec![count.as_str()];
    inputs.extend(base.iter().chain(now).flat_map(|(p, t)| [*p, *t]));
    let t = git_fixture::template_with(name, include_str!("check_growth_approval.rs"), &inputs, |b, _, inputs| {
        let (count, files) = inputs.split_first().unwrap();
        let (base, now) = files.split_at(2 * count.parse::<usize>().unwrap());
        for [path, text] in base.as_chunks().0 {
            write(b, path, text);
        }
        git(b, &["init", "-q", "-b", "main"]);
        git_fixture::lf_only(b);
        git(b, &["add", "."]);
        git(b, &["commit", "-q", "-m", "base"]);
        git(b, &["checkout", "-q", "-b", "topic"]);
        for [path, text] in now.as_chunks().0 {
            write(b, path, text);
        }
        git(b, &["add", "."]);
        git(b, &["commit", "-q", "-m", "topic"]);
    });
    let d = tempfile::tempdir().unwrap();
    git_fixture::copy_tree(&t, d.path());
    d
}

/// The digest by its definition: SHA-256 (hex) of the sorted keys joined by a newline.
fn digest(keys: &[impl AsRef<str>]) -> String {
    let mut k: Vec<&str> = keys.iter().map(AsRef::as_ref).collect();
    k.sort_unstable();
    Sha256::digest(k.join("\n").as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn gates(check: &str, by: &str, count: usize, digest: &str) -> String {
    format!(
        "version = 1\n[[register_growth]]\ncheck = \"{check}\"\nby = \"{by}\"\ndate = \"2026-11-27\"\ncount = {count}\ndigest = \"{digest}\"\n"
    )
}

/// One list: how to make its growing repository and run its check, and the exact keys it added; its growth finding is told by its type.
struct List {
    id: &'static str,
    keys: Vec<String>,
    tree: fn() -> TempDir,
    run: fn(&Path) -> Vec<Finding>,
}

impl List {
    /// The growth findings after the tree holds `gates_text` as docs/gates.toml (committed, as the user's line would be).
    fn growth_with(&self, gates_text: Option<&str>) -> Vec<Finding> {
        let d = (self.tree)();
        if let Some(t) = gates_text {
            write(d.path(), "docs/gates.toml", t);
            git(d.path(), &["add", "."]);
            git(d.path(), &["commit", "-q", "-m", "the gates line"]);
        }
        (self.run)(d.path())
            .into_iter()
            .filter(|f| f.base == Some(BaseFinding::Growth))
            .collect()
    }
}

fn lists() -> Vec<List> {
    vec![
        List {
            id: "C173",
            keys: vec!["scripts/hidden.sh\0tooling file".into()],
            tree: c173_tree,
            run: c173_run,
        },
        List {
            id: "C186",
            keys: vec![format!("scripts/new.sh\0{}", server())],
            tree: c186_tree,
            run: c186_run,
        },
        List {
            id: "C53",
            keys: vec!["a.rs\0h2".into()],
            tree: c53_tree,
            run: c53_run,
        },
    ]
}

fn options(root: &Path, id: &str) -> RunOptions {
    RunOptions {
        root: root.to_path_buf(),
        config: Config::bare("fixture"),
        scope: None,
        only: Some(vec![id.into()]),
        files: None,
        today: "2026-11-27".into(),
        base_ref: Some("main".into()),
        ci: Some(false),
        main_run: false,
    }
}

// C173 as it ships: the allow list gains an entry.
fn allow_text(paths: &[&str]) -> String {
    let list: Vec<String> = paths
        .iter()
        .map(|p| format!("{{\"path\": \"{p}\", \"site\": \"tooling file\", \"reason\": \"baseline: ported later\"}}"))
        .collect();
    format!("{{\"allow\": [{}]}}", list.join(", "))
}
fn c173_tree() -> TempDir {
    repo(
        "growth-approval-c173",
        &[(ALLOW, &allow_text(&["scripts/old.sh"])), ("scripts/old.sh", "x\n")],
        &[
            (ALLOW, &allow_text(&["scripts/old.sh", "scripts/hidden.sh"])),
            ("scripts/hidden.sh", "x\n"),
        ],
    )
}
fn c173_run(root: &Path) -> Vec<Finding> {
    run_checks(&options(root, "C173"), &registry()).unwrap().findings
}

// C186 as it ships: its list gains a use of the project's server.
fn server() -> &'static str {
    paddock_dev::ci_server::REAL.trim_start_matches("https://")
}
fn c186_text(paths: &[&str]) -> String {
    let list: Vec<String> = paths
        .iter()
        .map(|p| {
            format!(
                "{{\"path\": \"{p}\", \"site\": \"{}\", \"reason\": \"the project's own server\"}}",
                server()
            )
        })
        .collect();
    format!("{{\"allow\": [{}]}}", list.join(", "))
}
fn c186_tree() -> TempDir {
    let list = paddock_dev::check::c186::ALLOW;
    let uses = &format!("curl {}\n", paddock_dev::ci_server::REAL);
    repo(
        "growth-approval-c186",
        &[(list, &c186_text(&["scripts/old.sh"])), ("scripts/old.sh", uses)],
        &[(list, &c186_text(&["scripts/old.sh", "scripts/new.sh"])), ("scripts/new.sh", uses)],
    )
}
fn c186_run(root: &Path) -> Vec<Finding> {
    run_checks(&options(root, "C186"), &registry()).unwrap().findings
}

// C53: the liveness baseline gains a site.
fn c53_tree() -> TempDir {
    let base = "{\"sites\":[{\"file\":\"a.rs\",\"line\":1,\"hash\":\"h1\"}]}";
    let now = "{\"sites\":[{\"file\":\"a.rs\",\"line\":1,\"hash\":\"h1\"},{\"file\":\"a.rs\",\"line\":2,\"hash\":\"h2\"}]}";
    repo(
        "growth-approval-c53",
        &[("conformance/baselines/C53.json", base), ("a.rs", "fn main() {}\n")],
        &[("conformance/baselines/C53.json", now)],
    )
}
fn c53_run(root: &Path) -> Vec<Finding> {
    run_checks(&options(root, "C53"), &registry()).unwrap().findings
}

/// A list that its reader refuses at the merge base: the finding holds the reader's own reason, whichever check asked.
#[test]
fn a_list_of_another_form_at_the_base_says_what_its_reader_says() {
    let config = paddock_dev::check::c202::CONFIG;
    let c202 = format!("{}/a.rs", "tools/paddock-dev/src");
    let good = allow_text(&["scripts/old.sh"]);
    let approvals = "version = 1\n[[approved]]\ncontract = \"crates/paddock.ci.json\"\nby = \"user\"\ndate = \"2026-11-23\"\nwhy = \"x\"\nentries = [\"only macos-latest a\"]\n";
    let contract = r#"{"hostTests":{"only":[{"os":"macos-latest","name":"a","reason":"a control of this test"}]}}"#;
    let audit = r#"{"allow":[{"id":"GHSA-aaaa-bbbb-cccc","reason":"x","approvedBy":"user","approved":"2026-11-18"}]}"#;
    for (name, id, file, broken, now, beside, says) in [
        (
            "base-form-c173",
            "C173",
            ALLOW,
            r#"{"allow":[{"path":"a"}]}"#,
            good.as_str(),
            "scripts/old.sh",
            "a site",
        ),
        (
            "base-form-c195",
            "C195",
            "scripts/npm-audit-allow.json",
            "{ cut",
            audit,
            "a.md",
            "line 1",
        ),
        (
            "base-form-c202",
            "C202",
            config,
            "not_held = 1\n",
            "not_held = [\"a\"]\n",
            c202.as_str(),
            "not_held",
        ),
        (
            "base-form-c155-approvals",
            "C155",
            "docs/os-removals.toml",
            "approved = [1\n",
            approvals,
            "a.md",
            "TOML",
        ),
        (
            "base-form-c155-contract",
            "C155",
            "crates/paddock.ci.json",
            "{ cut",
            contract,
            "crates/Cargo.toml",
            "line 1",
        ),
    ] {
        let d = repo(name, &[(file, broken), (beside, "")], &[(file, now)]);
        let found = run_checks(&options(d.path(), id), &registry()).unwrap().findings;
        let said: Vec<&str> = found.iter().map(|f| f.message.as_str()).collect();
        let at = "cannot be parsed: ";
        assert!(
            said.iter().any(|m| m.split_once(at).is_some_and(|(_, why)| why.contains(says))),
            "{name}: {said:#?}"
        );
    }
}

/// Positive control: before any approval each list's growth is one error at its list that prints the exact line the user adds.
#[test]
fn every_list_keeps_its_growth_finding_without_an_approval_and_prints_the_line_to_add() {
    for l in lists() {
        let found = l.growth_with(None);
        assert_eq!(found.len(), 1, "{}: {found:?}", l.id);
        assert_eq!(found[0].severity, Severity::Error, "{}", l.id);
        let want = format!(
            "[[register_growth]] check = \"{}\", by = \"user\", date = \"<day>\", count = {}, digest = \"{}\"",
            l.id,
            l.keys.len(),
            digest(&l.keys)
        );
        assert!(found[0].fix.contains(&want), "{}: {}", l.id, found[0].fix);
    }
}

#[test]
fn a_matching_entry_by_the_user_turns_each_growth_finding_off() {
    for l in lists() {
        let g = gates(l.id, "user", l.keys.len(), &digest(&l.keys));
        let found = l.growth_with(Some(&g));
        assert!(found.is_empty(), "{}: {found:?}", l.id);
    }
}

#[test]
fn a_digest_of_other_additions_a_wrong_count_a_line_that_is_not_the_users_or_another_checks_clear_nothing_and_say_why() {
    for l in lists() {
        let right = digest(&l.keys);
        let cases = [
            (gates(l.id, "user", l.keys.len(), &digest(&["something else"])), "`digest` is not"),
            (gates(l.id, "user", l.keys.len() + 1, &right), "`count` is not"),
            (gates(l.id, "coordinator", l.keys.len(), &right), "not `by = \"user\"`"),
        ];
        for (text, why) in cases {
            let found = l.growth_with(Some(&text));
            assert_eq!(found.len(), 1, "{}: {why}: {found:?}", l.id);
            assert!(
                found[0].message.contains("does not match") && found[0].message.contains(why),
                "{}: {}",
                l.id,
                found[0].message
            );
        }
        // The user's line for another check is not this check's: the finding stands as if there were none.
        let other = gates("C999", "user", l.keys.len(), &right);
        let found = l.growth_with(Some(&other));
        assert_eq!(found.len(), 1, "{}: {found:?}", l.id);
        assert!(!found[0].message.contains("does not match"), "{}", found[0].message);
    }
}

/// The JavaScript host (`conformance/src/util/baseline.mjs`, which still blocks C71, C104, C115, C135 and its C139 in CI's conformance
/// line) reads the same `[[register_growth]]` entries with the same digest: for each case both readers agree on whether the user's entry
/// approves the additions, and on the digest itself (keys with a NUL, and an astral and a BMP character whose byte order differs from
/// their UTF-16 order).
#[test]
fn the_javascript_reader_agrees_with_the_rust_reader_on_digest_and_approval() {
    use super::check::{has_node, node, skip};
    use paddock_approvals::{Verdict, growth_digest, judge_growth, parse_gates};
    let growth_approved = |gates: &str, check: &str, keys: &[String]| {
        let records = parse_gates(gates).map(|g| g.growth).unwrap_or_default();
        judge_growth(&records, check, keys) == Verdict::Approved
    };
    if !has_node() {
        return skip("node is not installed");
    }
    let keys: Vec<String> = ["a.rs\0h2", "\u{FF5E}", "\u{1F600}", "b"].iter().map(|k| k.to_string()).collect();
    let right = growth_digest(&keys);
    assert_eq!(right, digest(&keys), "the Rust digest is the definition");
    let cases: Vec<(String, String)> = vec![
        ("C139".into(), gates("C139", "user", 4, &right)),
        ("C139".into(), gates("C139", "user", 4, &digest(&["x"]))),
        ("C139".into(), gates("C139", "user", 3, &right)),
        ("C139".into(), gates("C139", "coordinator", 4, &right)),
        ("C139".into(), gates("C53", "user", 4, &right)),
        ("C139".into(), "version = 1\n".into()),
        (
            "C139".into(),
            format!("{}\n[[other]]\ncheck = \"C139\"\n", gates("C139", "user", 4, &right)),
        ),
    ];
    let want: Vec<bool> = cases.iter().map(|(c, g)| growth_approved(g, c, &keys)).collect();
    assert_eq!(
        want,
        [true, false, false, false, false, false, true],
        "the Rust reader's own answers"
    );
    let input = serde_json::json!({"keys": keys, "cases": cases}).to_string();
    let js = node(
        r#"
import { pathToFileURL } from 'node:url';
import { join } from 'node:path';
const { growthApproved, growthDigest } = await import(pathToFileURL(join(process.cwd(), 'conformance/src/util/baseline.mjs')).href);
const { keys, cases } = JSON.parse(process.env.GA_INPUT);
process.stdout.write(JSON.stringify({ digest: growthDigest(keys), approved: cases.map(([c, g]) => growthApproved(g, c, keys)) }));
"#,
        &[("GA_INPUT", input)],
    );
    let js: serde_json::Value = serde_json::from_str(&js).unwrap();
    assert_eq!(js["digest"], right.as_str());
    assert_eq!(js["approved"], serde_json::json!(want));
}

/// The stage of a run: an explicit `PADDOCK_APPROVAL_STAGE` wins, else the ref CI says (`PADDOCK_APPROVAL_STAGE_FROM_REF`, mapped by
/// `paddock_approvals::Stage::from_ref`), else landing, the strictest (user decision 125).
#[test]
fn the_stage_is_the_explicit_variable_else_the_ref_else_landing() {
    use paddock_approvals::Stage;
    use paddock_dev::check::growth_approval::{STAGE_ENV, STAGE_FROM_REF_ENV, stage_from_env};
    let stage = |pairs: &[(&str, &str)]| {
        let pairs: Vec<(String, String)> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        stage_from_env(&|k| pairs.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()))
    };
    assert_eq!(stage(&[]), Ok(Stage::Landing));
    assert_eq!(stage(&[(STAGE_FROM_REF_ENV, "refs/heads/train/x")]), Ok(Stage::Landing));
    assert_eq!(stage(&[(STAGE_FROM_REF_ENV, "refs/heads/trial/x")]), Ok(Stage::Trial));
    assert_eq!(stage(&[(STAGE_FROM_REF_ENV, "refs/heads/main")]), Ok(Stage::Landing));
    assert_eq!(
        stage(&[(STAGE_FROM_REF_ENV, "")]),
        Ok(Stage::Landing),
        "an empty ref (a skipped expression) is landing"
    );
    // the explicit name wins over the ref, either way
    assert_eq!(
        stage(&[(STAGE_ENV, "branch-push"), (STAGE_FROM_REF_ENV, "refs/heads/main")]),
        Ok(Stage::BranchPush)
    );
    assert_eq!(
        stage(&[(STAGE_ENV, "landing"), (STAGE_FROM_REF_ENV, "refs/heads/train/x")]),
        Ok(Stage::Landing)
    );
    // a name that is no stage is an error, never a default, even beside a ref
    let e = stage(&[(STAGE_ENV, "nonsense"), (STAGE_FROM_REF_ENV, "refs/heads/main")]).unwrap_err();
    assert!(e.contains(STAGE_ENV) && e.contains("nonsense"), "{e}");
}

/// ci.yml declares the ONE line that tells `./dev` the ref (a shared file: a single declared line), at the workflow level so every job
/// that runs a check inherits it; read through paddock-ci-config's YAML parser, never a regex (ER-42).
#[test]
fn ci_yml_declares_the_one_ref_line_for_the_stage() {
    use paddock_dev::check::growth_approval::STAGE_FROM_REF_ENV;
    let root = super::check::repo_root();
    let text = std::fs::read_to_string(root.join(".gitea/workflows/ci.yml")).unwrap();
    let doc = paddock_ci_config::yaml::parse(&text).unwrap();
    let env = doc.get("env").expect("ci.yml has a workflow-level env");
    assert_eq!(env.get_text(STAGE_FROM_REF_ENV), Some("${{ github.ref }}"));
    // positive control: the reader does see a line that is not there
    assert_eq!(env.get_text("PADDOCK_NO_SUCH_LINE"), None);
}

// A record the merge base's register already carries is spent: the growth it approved is in the base the tree inherits. It is never a
// stale growth approval for that tree; only a record the branch itself adds, with no growth behind it, is (third instance of the class:
// C155 f4903db9a1, C186 972e1741ba, C173 bbf99f6c14).

fn spent_record() -> String {
    gates("C173", "user", 1, &digest(&["scripts/hidden.sh\0tooling file"]))
}

/// The findings of C173 (growth does not block here: the allow list did not change) at the landing stage on the tree at `root`.
fn c173_stale_run(root: &Path) -> Vec<Finding> {
    c173_run(root)
}

/// A repository whose `main` landed an allow list and, in its tip commit, the user's record of growth that landed with it.
fn main_with_spent_record() -> TempDir {
    let d = tempfile::tempdir().unwrap();
    git_fixture::copy_tree(&spent_record_built(), d.path());
    d
}

/// The one that every test copies.
fn spent_record_built() -> std::path::PathBuf {
    let recipe = include_str!("check_growth_approval.rs");
    git_fixture::template_with("growth-approval-spent-record", recipe, &[ALLOW], |b, _, inputs| {
        let [allow] = inputs else { unreachable!() };
        write(b, allow, &allow_text(&["scripts/old.sh"]));
        write(b, "scripts/old.sh", "x\n");
        git(b, &["init", "-q", "-b", "main"]);
        git_fixture::lf_only(b);
        git(b, &["add", "."]);
        git(b, &["commit", "-q", "-m", "base"]);
        write(b, "docs/gates.toml", &spent_record());
        git(b, &["add", "."]);
        git(b, &["commit", "-q", "-m", "the growth landed with its record"]);
    })
}

/// A branch with the used-up record, on a main whose register is `main_gates`; `grown` when it adds an entry to a list, `never` when no
/// version of main's register can be read.
fn branch_on(main_gates: &str, grown: bool, never: bool) -> TempDir {
    let flag = |on: bool| if on { "yes" } else { "" };
    let base = spent_record_built();
    let inputs = [main_gates, flag(grown), flag(never), ALLOW, base.to_str().unwrap()];
    let recipe = include_str!("check_growth_approval.rs");
    let t = git_fixture::template_with("growth-approval-branch-on", recipe, &inputs, |b, _, inputs| {
        let [main_gates, grown, never, allow, base] = inputs else {
            panic!("{inputs:?}")
        };
        git_fixture::copy_tree(Path::new(base), b);
        let commit = |message: &str| {
            git(b, &["add", "."]);
            git(b, &["commit", "-q", "-m", message]);
        };
        if !never.is_empty() {
            git(b, &["checkout", "-q", "--orphan", "never"]);
            write(b, "docs/gates.toml", "[[");
            commit("broken from the start");
            git(b, &["branch", "-qf", "main", "never"]);
            git(b, &["checkout", "-q", "main"]);
        }
        write(b, "docs/gates.toml", main_gates);
        commit("main's register");
        git(b, &["checkout", "-q", "-b", "topic"]);
        write(b, "docs/gates.toml", &spent_record());
        if !grown.is_empty() {
            write(b, allow, &allow_text(&["scripts/old.sh", "scripts/hidden.sh"]));
            write(b, "scripts/hidden.sh", "x\n");
        }
        write(b, "notes.txt", "x\n");
        commit("topic");
    });
    let d = tempfile::tempdir().unwrap();
    git_fixture::copy_tree(&t, d.path());
    d
}

#[test]
fn a_spent_record_on_the_tip_of_main_is_not_a_stale_growth_approval() {
    let d = main_with_spent_record();
    let found = c173_stale_run(d.path());
    assert!(
        found.iter().all(|f| f.severity != Severity::Error),
        "main's own tip is not stale: {found:?}"
    );
}

#[test]
fn a_spent_record_a_branch_inherits_by_merging_main_is_not_stale_either() {
    let d = main_with_spent_record();
    git(d.path(), &["checkout", "-q", "-b", "topic", "HEAD^"]);
    write(d.path(), "notes.txt", "a change of the branch\n");
    git(d.path(), &["add", "."]);
    git(d.path(), &["commit", "-q", "-m", "topic"]);
    git(d.path(), &["merge", "-q", "--no-ff", "-m", "merge main", "main"]);
    let found = c173_stale_run(d.path());
    assert!(
        found.iter().all(|f| f.severity != Severity::Error),
        "an inherited record is not stale: {found:?}"
    );
}

/// Main's register at the base: broken text gives way to the version before it, whose record is used up; approvals of a form that nobody
/// knows are said, and then no record counts, neither for growth nor as a stale one.
#[test]
fn a_base_register_that_cannot_be_read_uses_nothing_up_in_silence() {
    let findings_on = |d: TempDir| {
        let found = c173_run(d.path()).into_iter().filter(|f| f.severity == Severity::Error);
        found.collect::<Vec<_>>()
    };
    let findings = |gates: &str, grown: bool| findings_on(branch_on(gates, grown, false));
    let run = |gates: &str, grown: bool| findings(gates, grown).into_iter().map(|f| f.message).collect::<Vec<_>>();
    let no_toml = format!("{}\n[[", spent_record());
    assert_eq!(run(&no_toml, false), Vec::<String>::new(), "the branch that repairs it lands");
    let used = run(&no_toml, true);
    assert!(
        used.len() == 1 && !used[0].contains("not measured"),
        "the record is used up: {used:?}"
    );
    // Main has no version that can be read: no record counts, and the step doesn't ask for a new one.
    let said = findings_on(branch_on("[[ # still", true, true));
    assert!(
        said.len() == 1 && said[0].message.contains("every version before it") && !said[0].fix.contains("The user records it"),
        "{said:?}"
    );
    let other_form = format!("defect = 3\n{}", spent_record());
    for grown in [true, false] {
        let said = findings(&other_form, grown);
        assert!(
            said.len() == 1 && said[0].message.contains("not measured") && said[0].message.contains("is not an array of tables"),
            "{grown}: {said:?}"
        );
        // The record is there already, and a fetch changes nothing.
        assert!(said[0].fix.contains("both its readers"), "{grown}: {said:?}");
        assert!(
            !said[0].fix.contains("The user records it") && !said[0].fix.contains("git fetch"),
            "{said:?}"
        );
    }
}

/// Positive control: a record the branch itself adds, with no growth behind it, is still a stale growth approval (an error at landing).
#[test]
fn a_record_the_branch_adds_with_no_growth_behind_it_is_still_stale() {
    let d = repo(
        "growth-approval-unbacked-record",
        &[(ALLOW, &allow_text(&["scripts/old.sh"])), ("scripts/old.sh", "x\n")],
        &[("docs/gates.toml", &spent_record())],
    );
    let found = c173_stale_run(d.path());
    let errors: Vec<&Finding> = found.iter().filter(|f| f.severity == Severity::Error).collect();
    assert_eq!(errors.len(), 1, "{found:?}");
    assert_eq!(errors[0].file, "docs/gates.toml");
}

/// A spent record cannot approve a repeat of the same key (count 1 to 2 landed with its record; 2 to 3 on a branch has the same digest):
/// the repeat needs its own record. Main's own tip, where the record landed with its growth, stays unfiltered.
fn c53_counts(count_on_main: u32, count_on_topic: Option<u32>, record_on_main: bool) -> TempDir {
    // `count` sites with one hash: one key, counted.
    let sites = |n: u32| {
        let list: Vec<String> = (1..=n)
            .map(|i| format!("{{\"file\":\"a.rs\",\"line\":{i},\"hash\":\"h1\"}}"))
            .collect();
        format!("{{\"sites\":[{}]}}", list.join(","))
    };
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "a.rs", "fn main() {}\n");
    write(d.path(), "conformance/baselines/C53.json", &sites(1));
    git(d.path(), &["init", "-q", "-b", "main"]);
    git(d.path(), &["add", "."]);
    git(d.path(), &["commit", "-q", "-m", "base"]);
    write(d.path(), "conformance/baselines/C53.json", &sites(count_on_main));
    if record_on_main {
        write(d.path(), "docs/gates.toml", &gates("C53", "user", 1, &digest(&["a.rs\0h1"])));
    }
    git(d.path(), &["add", "."]);
    git(d.path(), &["commit", "-q", "-m", "the growth landed with its record"]);
    if let Some(n) = count_on_topic {
        git(d.path(), &["checkout", "-q", "-b", "topic"]);
        write(d.path(), "conformance/baselines/C53.json", &sites(n));
        git(d.path(), &["add", "."]);
        git(d.path(), &["commit", "-q", "-m", "topic"]);
    }
    d
}

fn growth_of(d: &TempDir) -> Vec<Finding> {
    c53_run(d.path())
        .into_iter()
        .filter(|f| f.base == Some(BaseFinding::Growth))
        .collect()
}

#[test]
fn a_spent_record_does_not_approve_a_repeat_of_the_same_key_on_a_branch() {
    let d = c53_counts(2, Some(3), true);
    let found = growth_of(&d);
    assert_eq!(found.len(), 1, "the repeat (2 to 3) needs its own record: {found:?}");
    assert_eq!(found[0].severity, Severity::Error);
}

#[test]
fn main_s_own_growth_with_its_record_is_judged_unfiltered() {
    let d = c53_counts(2, None, true);
    assert!(
        growth_of(&d).is_empty(),
        "the record that landed with its growth approves it on main"
    );
    // Positive control: the same growth with no record is a finding.
    assert_eq!(growth_of(&c53_counts(2, None, false)).len(), 1);
}

/// Fourth case: main dropped the record (a landing removed it), the branch still carries it and has not merged main: the merge base
/// carries it, so it is spent for the branch and nothing is reported.
#[test]
fn a_record_main_has_since_dropped_is_silent_on_a_branch_that_has_not_merged_main() {
    let d = main_with_spent_record();
    git(d.path(), &["checkout", "-q", "-b", "topic"]);
    write(d.path(), "notes.txt", "the branch\n");
    git(d.path(), &["add", "."]);
    git(d.path(), &["commit", "-q", "-m", "topic"]);
    git(d.path(), &["checkout", "-q", "main"]);
    git(d.path(), &["rm", "-q", "docs/gates.toml"]);
    git(d.path(), &["commit", "-q", "-m", "a landing removed the spent record"]);
    git(d.path(), &["checkout", "-q", "topic"]);
    let found = c173_stale_run(d.path());
    assert!(found.iter().all(|f| f.severity != Severity::Error), "{found:?}");
}

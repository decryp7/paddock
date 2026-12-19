//! `./dev port retire` (decisions 379, 399): one test per register it reads, on an in-memory repository. Each reads the register
//! through its own parser, drops or lists exactly the retired file's mentions, and leaves a similar name alone.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_cli::CliError;
use paddock_dev::port_retire::{Action, PROFILES, TOOLING, Tree, retire_tree};
use std::cell::RefCell;
use std::collections::BTreeMap;

#[derive(Default)]
struct Mem {
    files: RefCell<BTreeMap<String, String>>,
    names: Vec<String>,
}

impl Mem {
    fn with(files: &[(&str, &str)]) -> Mem {
        Mem {
            files: RefCell::new(files.iter().map(|(p, t)| ((*p).to_string(), (*t).to_string())).collect()),
            names: files.iter().map(|(p, _)| (*p).to_string()).collect(),
        }
    }
    fn text(&self, p: &str) -> String {
        self.files.borrow().get(p).cloned().unwrap()
    }
}

impl Tree for Mem {
    fn files(&self) -> &[String] {
        &self.names
    }
    fn read(&self, p: &str) -> Option<String> {
        self.files.borrow().get(p).cloned()
    }
    fn write(&self, p: &str, t: &str) -> Result<(), CliError> {
        self.files.borrow_mut().insert(p.into(), t.into());
        Ok(())
    }
}

const OLD: &str = "scripts/old-tool.mjs";

fn entry(path: &str) -> String {
    format!("{{\"path\":\"{path}\",\"site\":\"tooling file\",\"reason\":\"baseline\"}}")
}

fn run(m: &Mem, apply: bool) -> Vec<(&'static str, String, Action)> {
    retire_tree(m, &[OLD.to_string()], &[], apply)
        .unwrap()
        .0
        .into_iter()
        .map(|f| (f.register, f.file, f.action))
        .collect()
}

#[test]
fn tooling_files_drops_the_retired_entry_only() {
    let t = format!(
        "{{\"review_by\":\"x\",\"allow\":[{},{},{}]}}",
        entry(OLD),
        entry("scripts/old-tool.mjs.bak"),
        entry("scripts/keep.mjs")
    );
    let m = Mem::with(&[(TOOLING, &t)]);
    assert_eq!(run(&m, true), vec![("tooling-files", TOOLING.into(), Action::Dropped)]);
    let v: serde_json::Value = serde_json::from_str(&m.text(TOOLING)).unwrap();
    let paths: Vec<&str> = v["allow"].as_array().unwrap().iter().map(|e| e["path"].as_str().unwrap()).collect();
    assert_eq!(paths, ["scripts/old-tool.mjs.bak", "scripts/keep.mjs"]);
    // --list changes nothing.
    let m2 = Mem::with(&[(TOOLING, &t)]);
    run(&m2, false);
    assert_eq!(m2.text(TOOLING), t);
}

#[test]
fn a_check_id_names_its_module_and_test_even_when_already_deleted() {
    let t = format!(
        "{{\"allow\":[{},{},{}]}}",
        entry("conformance/src/checks/C06-key-strip.mjs"),
        entry("conformance/test/c06-key-strip.test.mjs"),
        entry("conformance/src/checks/C060-other.mjs")
    );
    let m = Mem::with(&[(TOOLING, &t)]);
    let (found, _) = retire_tree(&m, &["C06".into()], &[], true).unwrap();
    assert_eq!(found.len(), 2);
    assert!(m.text(TOOLING).contains("C060-other") && !m.text(TOOLING).contains("C06-key"));
}

#[test]
fn an_allow_list_keeps_one_entry_a_line() {
    let text = format!("{{\"allow\": [\n  {},\n  {}\n]}}\n", entry("a.txt"), entry(OLD));
    let m = Mem::with(&[("conformance/c186-allow.json", &text)]);
    assert_eq!(
        run(&m, true),
        vec![("allow list", "conformance/c186-allow.json".into(), Action::Dropped)]
    );
    let after = m.text("conformance/c186-allow.json");
    serde_json::from_str::<serde_json::Value>(&after).expect("still JSON, no trailing comma");
    assert!(after.contains("a.txt") && !after.contains(OLD));
}

#[test]
fn checkout_profiles_drops_the_mention_and_lists_other_lines() {
    let p = format!("exclude lean art/sheets review\nmention {OLD} a golden\nmention keep.json why\ninclude lean {OLD}\n");
    let m = Mem::with(&[(PROFILES, &p)]);
    let got = run(&m, true);
    assert_eq!(
        got,
        vec![
            ("checkout-profiles", PROFILES.into(), Action::Dropped),
            ("checkout-profiles", PROFILES.into(), Action::Listed)
        ]
    );
    assert!(!m.text(PROFILES).contains("mention scripts/old-tool") && m.text(PROFILES).contains("mention keep.json"));
}

#[test]
fn a_golden_mention_is_added_once_and_only_when_it_names_an_excluded_path() {
    let p = "exclude lean art/sheets review\nmention tools/x/old.json an earlier golden\n\nbootstrap tools\n";
    let m = Mem::with(&[
        (PROFILES, p),
        ("tools/x/names.json", "see art/sheets/x.png"),
        ("tools/x/plain.json", "see art/sheetsx"),
    ]);
    let g = |m: &Mem, golden: &str| retire_tree(m, &[], &[golden.to_string()], true).unwrap().1;
    assert!(g(&m, "tools/x/plain.json").is_empty());
    assert_eq!(
        g(&m, "tools/x/names.json"),
        vec![("tools/x/names.json".to_string(), "art/sheets".to_string())]
    );
    assert!(g(&m, "tools/x/names.json").is_empty(), "a second run adds nothing");
    let after = m.text(PROFILES);
    assert_eq!(after.matches("mention tools/x/names.json").count(), 1);
    assert!(after.find("mention tools/x/names.json").unwrap() > after.find("mention tools/x/old.json").unwrap());
}

#[test]
fn known_copies_and_kept_folders_are_listed_by_their_own_names_never_rewritten() {
    let kc = format!("[[mechanism]]\nid = \"m\"\n[[mechanism.copy]]\npaths = [\"{OLD}\"]\n");
    let kf = format!("[[entry]]\nroot = \"x\"\nowner = \"{OLD} reads it\"\n");
    let m = Mem::with(&[
        ("docs/known-copies.toml", &kc),
        ("docs/kept-folders.toml", &kf),
        ("docs/other.toml", "a = \"scripts/old-tool.mjsx\"\n"),
    ]);
    assert_eq!(
        run(&m, true),
        vec![
            ("known-copies", "docs/known-copies.toml".into(), Action::Listed),
            ("kept-folders", "docs/kept-folders.toml".into(), Action::Listed)
        ]
    );
    assert_eq!(m.text("docs/known-copies.toml"), kc);
}

#[test]
fn contracts_are_read_as_json_and_workflows_as_text() {
    let m = Mem::with(&[
        ("apps/x/paddock.ci.json", &format!("{{\"scripts\":[\"node {OLD} --x\"]}}")),
        ("apps/y/paddock.ci.json", "{\"scripts\":[\"node other.mjs\"]}"),
        (".gitea/workflows/ci.yml", &format!("run: node {OLD}\n")),
    ]);
    assert_eq!(
        run(&m, true),
        vec![
            ("contract", "apps/x/paddock.ci.json".into(), Action::Listed),
            ("contract", ".gitea/workflows/ci.yml".into(), Action::Listed)
        ]
    );
}

#[test]
fn goldens_and_docs_that_name_the_file_are_listed() {
    let m = Mem::with(&[
        ("tools/paddock-dev/tests/golden/a.json", &format!("{{\"out\":\"{OLD}\"}}")),
        ("docs/guide.md", &format!("Run `{OLD}` first.")),
        ("docs/other.md", "nothing here"),
    ]);
    assert_eq!(
        run(&m, true),
        vec![
            ("golden", "tools/paddock-dev/tests/golden/a.json".into(), Action::Listed),
            ("docs", "docs/guide.md".into(), Action::Listed)
        ]
    );
}

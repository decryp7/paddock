//! The job token writes nothing unless a job says so (ER-54, least privilege). Every job has a `permissions` block, its own or the workflow's: one
//! without it gets the server's default, which can be write. No checkout leaves the token on disk, where every later program of the job can read it.
//! A caller grants what the workflow it calls asks for, because Gitea gives the called jobs the smaller of the two and says nothing
//! (services/actions/reusable_workflow.go, v28.5.0). A job that reads runs names `actions: read`; on a public repository the server allows that
//! read anyway, so no run would show a missing one. The workflows another repository copies (`.gitea/workflow-templates`) are held to the same.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::workflow_steps::workflows;
use std::collections::BTreeMap;
use yaml_rust2::{Yaml, YamlLoader};

/// The names Gitea knows (docs.gitea.com/usage/actions/token-permissions); `contents` stands for `code` and `releases`.
const SCOPES: [&str; 8] = [
    "code",
    "releases",
    "issues",
    "pull-requests",
    "actions",
    "wiki",
    "projects",
    "packages",
];

/// The `permissions` block that counts for a job: its own, else the workflow's. Gitea reads an empty key or a list as no block.
fn granted<'a>(doc: &'a Yaml, job: &'a Yaml) -> Option<&'a Yaml> {
    let block = |p: &&Yaml| p.as_hash().is_some() || p.as_str().is_some_and(|s| !s.is_empty());
    [&job["permissions"], &doc["permissions"]].into_iter().find(block)
}

fn level(value: Option<&str>) -> u8 {
    match value {
        Some("write" | "write-all") => 2,
        Some("read" | "read-all") => 1,
        _ => 0,
    }
}

/// What a job's token may do in each scope; `None` without a block.
fn token(doc: &Yaml, job: &Yaml) -> Option<BTreeMap<&'static str, u8>> {
    let block = granted(doc, job)?;
    let of = |scope: &'static str| {
        let wide = if ["code", "releases"].contains(&scope) {
            &block["contents"]
        } else {
            &Yaml::BadValue
        };
        let named = [&block[scope], wide].into_iter().find(|v| !v.is_badvalue());
        (scope, level(block.as_str().or(named.and_then(Yaml::as_str))))
    };
    Some(SCOPES.into_iter().map(of).collect())
}

/// The shared actions whose token input is the job's unless the caller says otherwise: each reads the repository's runs with it. A workflow
/// names them by a folder of its checkouts or by repository and tag.
fn reads_runs(uses: &str) -> bool {
    let Some(at) = uses.find(".gitea/actions/") else {
        return false;
    };
    let path = uses[at..].split('@').next().unwrap();
    let root = crate::full_tree(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let Ok(text) = std::fs::read_to_string(root.join(path).join("action.yml")) else {
        return false;
    };
    let doc = &YamlLoader::load_from_str(&text).unwrap()[0];
    let mut inputs = doc["inputs"].as_hash().into_iter().flatten();
    inputs.any(|(_, i)| i["default"].as_str() == Some("${{ github.token }}"))
}

/// Whether the job hands its token to `./dev` as PLAN_TOKEN, the name `./dev ci` reads runs with, or to such an action.
fn needs_actions(job: &Yaml) -> bool {
    let handed = |y: &Yaml| !y["env"]["PLAN_TOKEN"].is_badvalue();
    let steps = job["steps"].as_vec().map_or(&[][..], Vec::as_slice);
    handed(job) || steps.iter().any(|s| handed(s) || s["uses"].as_str().is_some_and(reads_runs))
}

/// Everything that is wrong, each as `file job: what`.
fn findings(all: &BTreeMap<String, String>) -> Vec<String> {
    let docs: BTreeMap<&String, Yaml> = all
        .iter()
        .map(|(f, t)| (f, YamlLoader::load_from_str(t).unwrap().swap_remove(0)))
        .collect();
    let mut out = Vec::new();
    for (file, doc) in &docs {
        for (id, job) in doc["jobs"].as_hash().unwrap() {
            let at = format!("{file} {}", id.as_str().unwrap());
            for s in job["steps"].as_vec().into_iter().flatten() {
                let checkout = s["uses"].as_str().is_some_and(|u| u.starts_with("actions/checkout@"));
                if checkout && s["with"]["persist-credentials"].as_bool() != Some(false) {
                    out.push(format!(
                        "{at}: the checkout leaves the job's token on disk (persist-credentials: false)"
                    ));
                }
            }
            let Some(has) = token(doc, job) else {
                out.push(format!("{at}: no permissions block"));
                continue;
            };
            if needs_actions(job) && has["actions"] == 0 {
                out.push(format!("{at}: reads runs without `actions: read`"));
            }
            let called = job["uses"].as_str().and_then(|u| u.strip_prefix("./.gitea/workflows/"));
            let Some(called) = called.map(|c| docs.get(&c.to_string()).expect("a called workflow is a file here")) else {
                continue;
            };
            for (inner, asks) in called["jobs"].as_hash().unwrap() {
                for (scope, wanted) in token(called, asks).into_iter().flatten().filter(|(s, w)| *w > has[s]) {
                    let right = ["", "read", "write"][usize::from(wanted)];
                    out.push(format!(
                        "{at}: grants less than {} asks for: {scope}: {right}",
                        inner.as_str().unwrap()
                    ));
                }
            }
        }
    }
    out
}

fn real() -> BTreeMap<String, String> {
    let root = crate::full_tree(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let templates = std::fs::read_dir(root.join(".gitea/workflow-templates"))
        .unwrap()
        .map(|e| e.unwrap());
    let templates = templates.map(|e| {
        let name = format!("template {}", e.file_name().to_string_lossy());
        (name, std::fs::read_to_string(e.path()).unwrap())
    });
    workflows()
        .into_iter()
        .chain(templates)
        .map(|(f, t)| (f, t.replace("\r\n", "\n")))
        .collect()
}

#[test]
fn every_job_names_its_rights_and_keeps_no_token() {
    let bad = findings(&real());
    assert!(
        bad.is_empty(),
        "the job token does more than the job needs, or less:\n{}",
        bad.join("\n")
    );
}

/// One thing put back in the real workflows at a time.
#[test]
fn each_fault_is_seen_in_the_real_workflows() {
    let with = |file: &str, from: &str, to: &str| {
        let mut all = real();
        let text = all.get_mut(file).unwrap();
        assert!(text.contains(from), "{file}: the control's text is gone: {from}");
        *text = text.replacen(from, to, 1);
        findings(&all)
    };
    let top = "\npermissions:\n  contents: read\n";
    let no_block = with("ci-image.yml", top, "\n");
    assert_eq!(no_block, ["ci-image.yml push_to_registry: no permissions block"]);
    let kept = with("debrief-fuzz.yml", "persist-credentials: false", "persist-credentials: true");
    assert!(kept.len() == 1 && kept[0].contains("on disk"), "{kept:?}");
    let both = "    permissions:\n      contents: read\n      actions: read\n";
    assert_eq!(
        with("gate-rows.yml", both, ""),
        ["gate-rows.yml rows: reads runs without `actions: read`"]
    );
    assert_eq!(
        with("debrief-fuzz.yml", both, ""),
        ["debrief-fuzz.yml gate: reads runs without `actions: read`"]
    );
    let template = with("template bench-nightly.yml", both, "");
    assert_eq!(template, ["template bench-nightly.yml plan: reads runs without `actions: read`"]);
    let weekly = with("weekly-apps.yml", "\n  actions: read\n", "\n");
    assert!(weekly.contains(&"weekly-apps.yml gate: reads runs without `actions: read`".to_string()));
    let calls = weekly
        .iter()
        .filter(|f| f.contains(": grants less than ") && f.ends_with("actions: read"));
    assert!(calls.count() > 1, "{weekly:?}");
    let call = format!("{both}    uses: ./.gitea/workflows/ci.yml\n");
    let caller = with("dyno-release.yml", &call, "    uses: ./.gitea/workflows/ci.yml\n");
    assert!(
        !caller.is_empty()
            && caller
                .iter()
                .all(|f| f.starts_with("dyno-release.yml gates: grants less than ") && f.ends_with("actions: read")),
        "{caller:?}"
    );
    let called = with("setup-windows-tests.yml", "\n  contents: read\n", "\n  contents: write\n");
    assert!(called.iter().any(|f| f.ends_with("releases: write")), "{called:?}");
}

#[test]
fn a_block_is_read_as_gitea_reads_it() {
    let of = |block: &str, scope: &str| {
        let doc = &YamlLoader::load_from_str(&format!("{block}jobs:\n  a:\n    runs-on: x\n")).unwrap()[0];
        token(doc, &doc["jobs"]["a"]).map(|t| t[scope])
    };
    assert_eq!(of("", "code"), None);
    assert_eq!(of("permissions:\n", "code"), None);
    assert_eq!(of("permissions:\n  - contents\n", "code"), None);
    assert_eq!(of("permissions: {}\n", "code"), Some(0));
    assert_eq!(of("permissions: read-all\n", "actions"), Some(1));
    assert_eq!(of("permissions: write-all\n", "wiki"), Some(2));
    let mixed = "permissions:\n  contents: write\n  code: read\n";
    assert_eq!(
        (of(mixed, "code"), of(mixed, "releases"), of(mixed, "actions")),
        (Some(1), Some(2), Some(0))
    );
}

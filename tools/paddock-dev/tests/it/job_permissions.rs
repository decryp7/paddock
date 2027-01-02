//! The job token writes nothing unless a job says so (ER-54, least privilege). Every job has a `permissions` block, its own or the workflow's: one
//! without it gets the server's default, which can be write. No checkout leaves the token on disk, where every later program of the job can read it.
//! A caller grants what the workflow it calls asks for, because Gitea gives the called jobs the smaller of the two and says nothing
//! (services/actions/reusable_workflow.go, v28.5.0). A job that reads runs names `actions: read`; on a public repository the server allows that
//! read anyway, so no run would show a missing one. The workflows another repository copies (`.gitea/workflow-templates`) are held to the same.
//! A form this file does not know (a scope, a level, a merge key, a workflow or shared action it cannot open) is a finding, never passed over.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::workflow_steps::{actions, called, is_checkout, parse, root, unread_steps, workflows};
use paddock_dev::ci_files;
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

/// What of a `permissions` block Gitea would read differently from the eye, and a write right that is not named on its job.
fn block_faults(block: &Yaml, of_the_workflow: bool) -> Vec<String> {
    let on_the_job = |right: &str| format!("{right}: name the write right on the job that needs it");
    match block {
        Yaml::BadValue => Vec::new(),
        Yaml::String(all) if all == "read-all" => Vec::new(),
        Yaml::String(all) if all == "write-all" => vec![on_the_job("write-all")],
        Yaml::Hash(rights) => {
            let mut out = Vec::new();
            for (scope, value) in rights {
                let (name, value) = (scope.as_str().unwrap_or("?"), value.as_str().unwrap_or("?"));
                let right = format!("{name}: {value}");
                if !(SCOPES.contains(&name) || name == "contents") || !["read", "write", "none"].contains(&value) {
                    out.push(format!("a right Gitea does not know, so it gives none: {right}"));
                } else if value == "write" && of_the_workflow {
                    out.push(on_the_job(&right));
                }
            }
            out
        }
        _ => vec!["a permissions block Gitea does not read, so another one counts".to_string()],
    }
}

/// Whether a `<<` stands anywhere below: this reader leaves it as a key of that name, and what it brings is not seen.
fn has_merge_key(node: &Yaml) -> bool {
    match node {
        Yaml::Array(a) => a.iter().any(has_merge_key),
        Yaml::Hash(h) => h.iter().any(|(k, v)| k.as_str() == Some("<<") || has_merge_key(v)),
        _ => false,
    }
}

/// Whether a shared action's token input is the job's unless the caller says otherwise: it reads the repository's runs with it.
fn reads_runs(uses: &str) -> bool {
    let action = ci_files::action_name(uses).and_then(|name| actions().get(name));
    let mut inputs = action.into_iter().filter_map(|a| a["inputs"].as_hash()).flatten();
    inputs.any(|(_, i)| i["default"].as_str().is_some_and(is_job_token))
}

fn is_job_token(value: &str) -> bool {
    let low = value.to_ascii_lowercase();
    ["github.token", "gitea.token", "secrets.github_token", "secrets.gitea_token"]
        .iter()
        .any(|name| low.contains(name))
}

/// Whether the job hands its token to `./dev` as PLAN_TOKEN, the name `./dev ci` reads runs with, or to such an action.
fn needs_actions(doc: &Yaml, job: &Yaml) -> bool {
    let handed = |y: &Yaml| !y["env"]["PLAN_TOKEN"].is_badvalue();
    let steps = job["steps"].as_vec().map_or(&[][..], Vec::as_slice);
    let action = |s: &Yaml| s["uses"].as_str().is_some_and(reads_runs);
    handed(doc) || handed(job) || steps.iter().any(|s| handed(s) || action(s))
}

/// Everything that is wrong, each as `file job: what`.
fn findings(all: &BTreeMap<String, String>) -> Vec<String> {
    let docs: BTreeMap<&String, Yaml> = all.iter().map(|(f, t)| (f, parse(t))).collect();
    let mut out = Vec::new();
    for (file, doc) in &docs {
        out.extend(block_faults(&doc["permissions"], true).into_iter().map(|f| format!("{file}: {f}")));
        if has_merge_key(doc) {
            out.push(format!("{file}: a YAML merge key (<<) is not read here: write out what it brings"));
        }
        if file.starts_with(ACTION) {
            out.extend(unread_steps(&doc["runs"]["steps"]).into_iter().map(|f| format!("{file}: {f}")));
            continue;
        }
        for (id, job) in doc["jobs"].as_hash().unwrap() {
            let at = format!("{file} {}", id.as_str().unwrap());
            out.extend(block_faults(&job["permissions"], false).into_iter().map(|f| format!("{at}: {f}")));
            if job["uses"].is_badvalue() {
                out.extend(unread_steps(&job["steps"]).into_iter().map(|f| format!("{at}: {f}")));
            }
            for s in job["steps"].as_vec().into_iter().flatten() {
                let uses = s["uses"].as_str().unwrap_or_default();
                if is_checkout(uses) && s["with"]["persist-credentials"].as_bool() != Some(false) {
                    out.push(format!(
                        "{at}: the checkout leaves the job's token on disk (persist-credentials: false)"
                    ));
                }
            }
            let Some(has) = token(doc, job) else {
                out.push(format!("{at}: no permissions block"));
                continue;
            };
            if needs_actions(doc, job) && has["actions"] == 0 {
                out.push(format!("{at}: reads runs without `actions: read`"));
            }
            if job["uses"].is_badvalue() {
                continue;
            }
            let uses = job["uses"].as_str().unwrap_or("?");
            let called = uses.strip_prefix("./.gitea/workflows/").map(str::to_string);
            let Some(called) = called.and_then(|c| docs.get(&c)) else {
                out.push(format!("{at}: the rights of the called workflow cannot be read: {uses}"));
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

/// What the name of a shared action starts with in the list of files.
const ACTION: &str = "action ";

fn real() -> BTreeMap<String, String> {
    let templates = ci_files::yaml_below(&root().join(".gitea/workflow-templates")).unwrap();
    assert!(!templates.is_empty(), "no template was read: the scan is broken");
    let templates = templates.into_iter().map(|(f, t)| (format!("template {f}"), t));
    let actions = ci_files::actions(&root()).unwrap().into_iter();
    let actions = actions.map(|(f, t)| (format!("{ACTION}{f}"), t));
    workflows().into_iter().chain(templates).chain(actions).collect()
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
    let gate = "    if: github.event_name == 'schedule'\n";
    assert_eq!(
        with("debrief-fuzz.yml", &format!("{gate}{both}"), gate),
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
    let called = with("setup-windows-tests.yml", "\n  contents: read\n", "\n  contents: write\n");
    assert!(called.iter().any(|f| f.ends_with("releases: write")), "{called:?}");
}

/// What this file cannot read, or reads differently from Gitea, is a finding and never passed over. Each form stands once in a real workflow.
#[test]
fn an_unknown_form_is_a_finding() {
    let with = |file: &str, from: &str, to: &str| {
        let mut all = real();
        let text = all.get_mut(file).unwrap();
        assert!(text.contains(from), "{file}: the control's text is gone: {from}");
        *text = text.replacen(from, to, 1);
        findings(&all)
    };
    let top = "\npermissions:\n  contents: read\n";
    let job = "\n  push_to_registry:\n";
    let call = "    uses: ./.gitea/workflows/ci.yml\n";
    let step = "      - name: Versions\n";
    let checkout =
        "actions/checkout@11d5960a326750d5838078e36cf38b85af677262 # v4.4.0\n        with:\n          persist-credentials: false\n";
    let commit = &checkout[..checkout.find(" #").unwrap()];
    let mut missed = Vec::new();
    for (file, from, to, says) in [
        ("ci-image.yml", top, "\npermissions: write-all\n", "name the write right on the job"),
        (
            "ci-image.yml",
            top,
            "\npermissions:\n  contents: write\n",
            "name the write right on the job",
        ),
        (
            "ci-image.yml",
            top,
            "\npermissions:\n  contents: read\n  code: write\n",
            "name the write right on the job",
        ),
        ("ci-image.yml", job, &format!("{job}    permissions: write-all\n"), "write-all"),
        (
            "ci-image.yml",
            job,
            &format!("{job}    permissions:\n"),
            "a permissions block Gitea does not read",
        ),
        (
            "ci-image.yml",
            job,
            &format!("{job}    permissions: [contents]\n"),
            "a permissions block Gitea does not read",
        ),
        (
            "ci-image.yml",
            job,
            &format!("{job}    permissions: {{ content: read }}\n"),
            "content: read",
        ),
        (
            "ci-image.yml",
            job,
            &format!("{job}    permissions: {{ contents: admin }}\n"),
            "contents: admin",
        ),
        ("ci-image.yml", job, &format!("{job}    <<: {{ x: y }}\n"), "merge key"),
        ("ci-image.yml", checkout, &format!("https://github.com/{commit}\n"), "on disk"),
        (
            "ci-image.yml",
            checkout,
            &format!("{}\n", commit.replace("actions/checkout", "Actions/Checkout")),
            "on disk",
        ),
        (
            "ci-image.yml",
            checkout,
            &format!("https://gitea.com/{}\n", commit.replace("checkout@", "checkout.git@")),
            "on disk",
        ),
        (
            "ci-image.yml",
            step,
            &format!("      - uses: ./tools/not-there\n{step}"),
            "cannot be read: ./tools/not-there",
        ),
        (
            "weekly-apps.yml",
            call,
            "    uses: someone/flows/.gitea/workflows/x.yml@v1\n",
            "called workflow cannot be read",
        ),
        (
            "weekly-apps.yml",
            call,
            "    uses: ./.gitea/workflows/not-there.yml\n",
            "called workflow cannot be read",
        ),
        ("weekly-apps.yml", call, "    uses: [x]\n", "called workflow cannot be read"),
        ("action setup-rust", "\nruns:\n", "\nruns:\n  <<: { x: y }\n", "merge key"),
        (
            "action setup-rust",
            "\n  steps:\n",
            "\n  steps: text\n  others:\n",
            "steps cannot be read",
        ),
        (
            "action setup-rust",
            "\n  steps:\n",
            "\n  steps:\n    - text\n",
            "a step cannot be read",
        ),
        (
            "action setup-rust",
            "\n  steps:\n",
            "\n  steps:\n    - uses: ./tools/not-there\n",
            "cannot be read: ./tools/not-there",
        ),
    ] {
        let found = findings_of(with(file, from, to), file);
        if !found.iter().any(|f| f.contains(says)) {
            missed.push(format!("{to:?} should say {says:?}: {found:?}"));
        }
    }
    assert!(missed.is_empty(), "{}", missed.join("\n"));
}

fn findings_of(found: Vec<String>, file: &str) -> Vec<String> {
    found.into_iter().filter(|f| f.starts_with(file)).collect()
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

/// Every job that may write, and the one that puts out the developer tool, has a name that `ci cancel --force` knows: it ends no run whose
/// release may be out (roadmap 2039). They are found by what they do, in every file. A job that only calls another workflow of ours hands its
/// rights on; the jobs of that one are looked at.
#[test]
fn a_job_that_writes_is_known_as_a_publishing_one() {
    let unknown = |all: &BTreeMap<String, String>| {
        let (mut files, mut jobs, mut releases, mut tool, mut out) = (0, 0, 0, 0, Vec::new());
        for (file, text) in all.iter().filter(|(f, _)| !f.starts_with(ACTION)) {
            files += 1;
            for (id, job) in parse(text)["jobs"].as_hash().unwrap() {
                jobs += 1;
                if called(job).is_some_and(|callee| all.contains_key(callee)) {
                    continue;
                }
                let rights = job["permissions"].as_hash().into_iter().flatten();
                let writes: Vec<_> = rights.filter(|(_, right)| right.as_str() == Some("write")).collect();
                let runs = job["steps"].as_vec().into_iter().flatten().filter_map(|s| s["run"].as_str());
                let uploads = runs.into_iter().any(|r| r.contains("dev-tool-publish.sh --upload"));
                if writes.is_empty() && !uploads {
                    continue;
                }
                releases += usize::from(writes.iter().any(|(scope, _)| scope.as_str() == Some("releases")));
                tool += usize::from(uploads);
                let id = id.as_str().unwrap();
                let name = job["name"].as_str().unwrap_or(id);
                if !paddock_dev::ci_runs::client::is_publish_job(name) {
                    out.push(format!("{file} {id}: {name}"));
                }
            }
        }
        let looked = format!("{jobs} jobs in {files} workflows: {releases} may write releases, {tool} put out the tool");
        println!("looked at {looked}");
        assert!(releases > 0 && tool > 0, "the scan no longer finds them: {looked}");
        out
    };
    let mut all = real();
    assert_eq!(unknown(&all), Vec::<String>::new());
    // The controls: the release stands in another file, under a name that nobody knows; and a call of a workflow that is not there is no excuse.
    super::workflow_steps::move_the_release(&mut all, "name: publish\n", "name: put it out\n");
    assert_eq!(unknown(&all), ["moved.yml publish: put it out"]);
    all.remove("moved.yml");
    assert_eq!(unknown(&all), ["dyno-release.yml release: release"]);
}

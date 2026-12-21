//! The node-caches action is the one place that decides a tag reads and writes no Actions cache (rule 78, ADR 0085 section 4; ER-22):
//! ci.yml runs on `v*` tags, so a caller's job of any workflow with a tag trigger reaches the action. Held by reading the YAML:
//! - every Actions-cache step of the action (`actions/cache`, `actions/cache/restore`) is guarded by the tag guard step's output;
//! - the guard step exists, comes first, and reads `github.ref`;
//! - no other workflow or action keeps npm or Angular caches through `actions/cache` on its own (it would need its own guard);
//! - every input a workflow passes to a local action is one the action declares (a typo'd `node-caches:` would silently do nothing), and
//!   the ci.yml `bundle` job passes `node-caches` to `bundle-app`, which passes `key-scope: bundle` on to `node-caches`.
//!
//! Each check has a red proof: the same function run on a planted text that breaks it.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::path::{Path, PathBuf};
use yaml_rust2::{Yaml, YamlLoader};

fn root() -> PathBuf {
    crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap())
}

fn action(name: &str) -> String {
    std::fs::read_to_string(root().join(format!(".gitea/actions/{name}/action.yml"))).unwrap()
}

fn steps(text: &str) -> Vec<Yaml> {
    YamlLoader::load_from_str(text).unwrap()[0]["runs"]["steps"]
        .as_vec()
        .cloned()
        .unwrap_or_default()
}

const GUARD: &str = "steps.guard.outputs.tag != 'true'";

/// The Actions-cache steps of an action text that no tag guard protects (their names), and the problems of the guard step itself.
fn unguarded(text: &str) -> Vec<String> {
    let all = steps(text);
    let mut out = Vec::new();
    match all.first() {
        Some(first) if first["id"].as_str() == Some("guard") && first["env"]["REF"].as_str().is_some_and(|r| r.contains("github.ref")) => {}
        _ => out.push("the first step is not the `guard` step reading github.ref".to_string()),
    }
    for step in &all {
        let uses = step["uses"].as_str().unwrap_or("");
        if (uses.starts_with("actions/cache@") || uses.starts_with("actions/cache/"))
            && !step["if"].as_str().is_some_and(|c| c.contains(GUARD))
        {
            out.push(step["name"].as_str().unwrap_or(uses).to_string());
        }
    }
    out
}

#[test]
fn every_actions_cache_step_of_node_caches_is_behind_the_tag_guard() {
    let found = unguarded(&action("node-caches"));
    assert!(found.is_empty(), "these steps can restore or save on a tag (rule 78): {found:?}");
    let cache_steps = steps(&action("node-caches"))
        .iter()
        .filter(|s| s["uses"].as_str().is_some_and(|u| u.starts_with("actions/cache")))
        .count();
    assert!(cache_steps >= 2, "the scan saw {cache_steps} cache steps: it is broken");
}

#[test]
fn the_guard_check_goes_red_on_a_step_a_tag_could_reach() {
    let planted = action("node-caches").replacen(
        "env.PADDOCK_ACTIONS_CACHE_DOWN != '1' && steps.guard.outputs.tag != 'true'",
        "env.PADDOCK_ACTIONS_CACHE_DOWN != '1'",
        1,
    );
    assert_ne!(
        planted,
        action("node-caches"),
        "the plant changed nothing: the proof proves nothing"
    );
    let found = unguarded(&planted);
    assert_eq!(found.len(), 1, "{found:?}");
    let no_guard = action("node-caches").replacen("id: guard", "id: other", 1);
    assert!(!unguarded(&no_guard).is_empty());
}

#[test]
fn no_other_file_keeps_npm_or_angular_caches_through_actions_cache_on_its_own() {
    let mut bad = Vec::new();
    let (mut scanned, mut cache_steps_seen) = (0, 0);
    for dir in [".gitea/workflows", ".gitea/actions"] {
        let base = root().join(dir);
        let mut files = Vec::new();
        collect(&base, &mut files);
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            scanned += 1;
            cache_steps_seen += text.matches("uses: actions/cache").count();
            // `/` always: the Windows runner spells a path with `\`.
            let rel = f.strip_prefix(root()).unwrap().to_string_lossy().replace('\\', "/");
            if rel.ends_with("actions/node-caches/action.yml") {
                continue;
            }
            if keeps_node_cache(&text) {
                bad.push(rel);
            }
        }
    }
    assert!(
        bad.is_empty(),
        "use ./.gitea/actions/node-caches (it holds the tag guard) instead of actions/cache for npm or Angular: {bad:?}"
    );
    // Read-count control: a moved folder must not turn the scan into a pass over nothing.
    assert!(scanned >= 30, "the scan read only {scanned} files below .gitea: it is broken");
    assert!(
        cache_steps_seen >= 5,
        "the scan saw only {cache_steps_seen} actions/cache steps: it is broken"
    );
}

/// A step that uses `actions/cache` with a path naming npm's or Angular's cache.
fn keeps_node_cache(text: &str) -> bool {
    let doc = &YamlLoader::load_from_str(text).unwrap()[0];
    let mut all: Vec<Yaml> = steps(text);
    if let Some(jobs) = doc["jobs"].as_hash() {
        for (_, job) in jobs {
            all.extend(job["steps"].as_vec().cloned().unwrap_or_default());
        }
    }
    all.iter().any(|s| {
        s["uses"].as_str().is_some_and(|u| u.starts_with("actions/cache"))
            && s["with"]["path"]
                .as_str()
                .is_some_and(|p| p.contains("npm") || p.contains(".angular"))
    })
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            collect(&p, out);
        } else if p.extension().is_some_and(|x| x == "yml" || x == "yaml") {
            out.push(p);
        }
    }
}

#[test]
fn the_check_for_a_private_npm_cache_goes_red_on_a_planted_step() {
    let planted = "jobs:\n  a:\n    runs-on: x\n    steps:\n      - uses: actions/cache@abc\n        with:\n          path: ~/.npm\n          key: k\n";
    assert!(keeps_node_cache(planted));
    assert!(!keeps_node_cache(
        "jobs:\n  a:\n    runs-on: x\n    steps:\n      - uses: actions/cache@abc\n        with:\n          path: target\n          key: k\n"
    ));
}

/// The inputs a local action declares.
fn declared(action_name: &str) -> Vec<String> {
    let doc = &YamlLoader::load_from_str(&action(action_name)).unwrap()[0];
    doc["inputs"]
        .as_hash()
        .map(|h| h.keys().filter_map(|k| k.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

/// The `(action, input)` pairs a workflow or action text passes that the action does not declare.
fn undeclared(text: &str, jobs_or_runs: &str) -> Vec<(String, String)> {
    let doc = &YamlLoader::load_from_str(text).unwrap()[0];
    let mut all: Vec<Yaml> = Vec::new();
    if jobs_or_runs == "runs" {
        all.extend(steps(text));
    } else if let Some(jobs) = doc["jobs"].as_hash() {
        for (_, job) in jobs {
            all.extend(job["steps"].as_vec().cloned().unwrap_or_default());
        }
    }
    let mut out = Vec::new();
    for s in all {
        let Some(uses) = s["uses"].as_str().and_then(|u| u.strip_prefix("./.gitea/actions/")) else {
            continue;
        };
        let name = uses.trim_end_matches('/');
        if !root().join(format!(".gitea/actions/{name}/action.yml")).is_file() {
            continue;
        }
        let ok = declared(name);
        if let Some(with) = s["with"].as_hash() {
            for k in with.keys().filter_map(|k| k.as_str()) {
                if !ok.iter().any(|d| d == k) {
                    out.push((name.to_string(), k.to_string()));
                }
            }
        }
    }
    out
}

#[test]
fn every_input_a_workflow_or_action_passes_to_a_local_action_is_declared_by_it() {
    let mut bad = Vec::new();
    let (mut files_read, mut passes) = (0, 0);
    for (dir, kind) in [(".gitea/workflows", "jobs"), (".gitea/actions", "runs")] {
        let mut files = Vec::new();
        collect(&root().join(dir), &mut files);
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            files_read += 1;
            passes += text.matches("uses: ./.gitea/actions/").count();
            for (a, k) in undeclared(&text, kind) {
                bad.push(format!("{}: {a} has no input `{k}`", f.strip_prefix(root()).unwrap().display()));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
    // Read-count control: the scan must have looked at files and at steps that pass inputs.
    assert!(files_read >= 30, "the scan read only {files_read} files: it is broken");
    assert!(passes >= 50, "the scan saw only {passes} local-action uses: it is broken");
}

#[test]
fn the_check_for_a_mistyped_input_goes_red_on_a_planted_one() {
    let planted = "jobs:\n  a:\n    runs-on: x\n    steps:\n      - uses: ./.gitea/actions/bundle-app\n        with:\n          node-cache: \"true\"\n";
    assert_eq!(undeclared(planted, "jobs"), [("bundle-app".to_string(), "node-cache".to_string())]);
}

#[test]
fn the_bundle_job_asks_for_the_caches_and_bundle_app_keeps_its_own_npm_key() {
    let ci = std::fs::read_to_string(root().join(".gitea/workflows/ci.yml")).unwrap();
    let doc = &YamlLoader::load_from_str(&ci).unwrap()[0];
    let bundle = doc["jobs"]["bundle"]["steps"].as_vec().unwrap();
    let step = bundle
        .iter()
        .find(|s| s["uses"].as_str() == Some("./.gitea/actions/bundle-app"))
        .expect("the bundle job uses bundle-app");
    assert_eq!(step["with"]["node-caches"].as_str(), Some("true"));
    assert!(declared("bundle-app").iter().any(|d| d == "node-caches"));
    let inner = steps(&action("bundle-app"));
    let call = inner
        .iter()
        .find(|s| s["uses"].as_str() == Some("./.gitea/actions/node-caches"))
        .expect("bundle-app uses node-caches");
    assert_eq!(
        call["with"]["key-scope"].as_str(),
        Some("bundle"),
        "a bundle job installs a subset: it must not save under the shared key"
    );
    assert!(declared("node-caches").iter().any(|d| d == "key-scope"));
}

/// The real command, on a tag and on a branch, over a workspace whose Angular cache is a link a branch run left.
#[cfg(unix)]
fn run_node_caches(git_ref: &str) -> (std::process::Output, PathBuf, PathBuf, String, impl Sized) {
    let guard = paddock_testkit::canonical_tempdir();
    let d = guard.path().to_path_buf();
    let (ws, kept, temp, env_file) = (d.join("ws"), d.join("kept-angular"), d.join("tmp"), d.join("github-env"));
    std::fs::create_dir_all(ws.join("ui/.angular")).unwrap();
    std::fs::create_dir_all(&kept).unwrap();
    std::fs::create_dir_all(&temp).unwrap();
    std::os::unix::fs::symlink(&kept, ws.join("ui/.angular/cache")).unwrap();
    let out = crate::dev_bin::command()
        .args(["ci", "node-caches", "--angular-dir", "ui", "--name", "x"])
        .env("RUNNER_OS", "Linux")
        .env("GITHUB_REF", git_ref)
        .env("GITHUB_WORKSPACE", &ws)
        .env("RUNNER_TEMP", &temp)
        .env("GITHUB_ENV", &env_file)
        .env("GITHUB_RUN_ID", "5")
        .output()
        .unwrap();
    let written = std::fs::read_to_string(&env_file).unwrap_or_default();
    (out, ws, kept, written, guard)
}

#[test]
#[cfg(unix)]
fn on_a_tag_the_kit_step_reads_no_kept_cache_whatever_the_os_and_a_branch_does() {
    let (out, ws, kept, written, _d) = run_node_caches("refs/tags/debrief-v1.0.0");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(written.contains("npm-cache-tag-5"), "{written}");
    assert!(
        std::fs::symlink_metadata(ws.join("ui/.angular/cache")).is_err(),
        "the kept link is removed"
    );
    assert!(kept.is_dir(), "what the link pointed at is never touched");
    // Red proof: the same command on a branch keeps the slot's folders and (re)links the Angular cache, so this test sees the difference.
    let (out, ws, _, written, _e) = run_node_caches("refs/heads/topic");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!written.contains("npm-cache-tag"), "{written}");
    assert!(
        std::fs::symlink_metadata(ws.join("ui/.angular/cache"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

/// What names a kept node cache of a host slot that branch runs fill (npm's download cache, the Angular build cache and the Windows
/// `node_modules` copy; rule 78: a tag reads none of them). Not every kept folder: `target` and `browser` are other kinds (a follow-up).
const KEPT_NODE_CACHE_FOLDERS: [&str; 3] = ["isolation path npm", "isolation path angular", "windows-node-modules.sh link"];

/// The steps of every job of a workflow with a tag trigger (or a reusable one, which a tag's workflow calls) that name a kept node cache folder
/// and have no `if` that turns them off on a tag: `(job, step name)`, and how many steps named one at all (the read count).
fn kept_folder_steps_a_tag_can_run(text: &str) -> (Vec<(String, String)>, usize, bool) {
    let doc = &YamlLoader::load_from_str(text).unwrap()[0];
    let on = &doc["on"];
    let reaches_a_tag = !on["push"]["tags"].is_badvalue() || !on["workflow_call"].is_badvalue();
    let (mut open, mut seen) = (Vec::new(), 0);
    if let Some(jobs) = doc["jobs"].as_hash() {
        for (id, job) in jobs {
            for step in job["steps"].as_vec().cloned().unwrap_or_default() {
                let run = step["run"].as_str().unwrap_or("");
                if !KEPT_NODE_CACHE_FOLDERS.iter().any(|k| run.contains(k)) {
                    continue;
                }
                seen += 1;
                let guarded = step["if"]
                    .as_str()
                    .is_some_and(|c| c.contains("!startsWith(github.ref, 'refs/tags/')"));
                if reaches_a_tag && !guarded {
                    open.push((
                        id.as_str().unwrap_or("?").to_string(),
                        step["name"].as_str().unwrap_or("?").to_string(),
                    ));
                }
            }
        }
    }
    (open, seen, reaches_a_tag)
}

#[test]
fn no_step_of_a_workflow_a_tag_can_run_names_a_kept_node_cache_folder_unguarded() {
    let mut bad = Vec::new();
    let (mut files, mut steps_seen, mut tag_files) = (0, 0, 0);
    let mut found = Vec::new();
    collect(&root().join(".gitea/workflows"), &mut found);
    for f in found {
        let text = std::fs::read_to_string(&f).unwrap();
        let (open, seen, tags) = kept_folder_steps_a_tag_can_run(&text);
        files += 1;
        steps_seen += seen;
        tag_files += usize::from(tags);
        for (job, step) in open {
            bad.push(format!("{}: job {job}, step `{step}`", f.file_name().unwrap().to_string_lossy()));
        }
    }
    assert!(
        bad.is_empty(),
        "a tag reads a kept node cache folder a branch run fills (rule 78); add `!startsWith(github.ref, 'refs/tags/')`: {bad:#?}"
    );
    // Read-count control: a renamed folder or a moved workflow must not turn the scan into a pass over nothing.
    assert!(
        files >= 20 && tag_files >= 8,
        "the scan read {files} workflows, {tag_files} reachable by a tag: it is broken"
    );
    assert!(
        steps_seen >= 4,
        "the scan saw only {steps_seen} steps naming a kept node cache folder: it is broken"
    );
}

#[test]
fn the_kept_node_cache_folder_check_goes_red_on_an_unguarded_step_and_not_on_a_guarded_one() {
    let wf = |cond: &str| {
        format!(
            "on:\n  push:\n    tags: [\"x-v*\"]\njobs:\n  a:\n    runs-on: x\n    steps:\n      - name: npm cache\n        {cond}\n        run: dir=\"$(bash conformance/ci/kit.sh isolation path npm)\"\n"
        )
    };
    let (open, seen, tags) = kept_folder_steps_a_tag_can_run(&wf("if: runner.os == 'Windows'"));
    assert!(
        tags && seen == 1 && open == [("a".to_string(), "npm cache".to_string())],
        "{open:?}"
    );
    let (open, _, _) = kept_folder_steps_a_tag_can_run(&wf("if: ${{ runner.os == 'Windows' && !startsWith(github.ref, 'refs/tags/') }}"));
    assert!(open.is_empty(), "{open:?}");
    // A workflow no tag reaches is not this check's business.
    let off_tag = "on:\n  push:\n    branches: [main]\njobs:\n  a:\n    runs-on: x\n    steps:\n      - name: n\n        run: bash conformance/ci/kit.sh isolation path npm\n";
    assert!(kept_folder_steps_a_tag_can_run(off_tag).0.is_empty());
}

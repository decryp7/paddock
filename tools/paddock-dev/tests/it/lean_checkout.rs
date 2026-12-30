//! The sparse `lean` checkout of the Linux jobs of ci.yml (conformance/ci/checkout-profiles.txt): one list of what it leaves out (the
//! `exclude lean` lines), the jobs that read an excluded path (`reads` lines) keep a full checkout, and a job that has the lean lines reads none.
//! A job that reads a picture folder it does not have would pass without looking (ER-33), so both directions are held here.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::path::Path;

fn root() -> std::path::PathBuf {
    crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap())
}

/// The `exclude lean` paths of the profile file, in order, and its `reads` lines as (job, path).
fn profile(text: &str) -> (Vec<String>, Vec<(String, String)>) {
    let excludes = paddock_dev::ci_host::kept_clone::excludes_of(text, "lean");
    let reads = text
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            (f.next() == Some("reads")).then(|| (f.next().unwrap_or("").to_string(), f.next().unwrap_or("").to_string()))
        })
        .collect();
    (excludes, reads)
}

/// The patterns a lean checkout has: `/*`, then `!/<path>/` for each exclusion (what kept-clone writes too).
fn lean_patterns(excludes: &[String]) -> Vec<String> {
    std::iter::once("/*".to_string())
        .chain(excludes.iter().map(|p| format!("!/{p}/")))
        .collect()
}

/// The jobs of a workflow text as (id, text).
fn jobs(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut in_jobs = false;
    for l in text.lines() {
        if l == "jobs:" {
            in_jobs = true;
        } else if in_jobs && l.starts_with("  ") && !l.starts_with("   ") && l.trim_end().ends_with(':') && !l.trim_start().starts_with('#')
        {
            out.push((l.trim().trim_end_matches(':').to_string(), String::new()));
        } else if let Some(last) = out.last_mut() {
            last.1.push_str(l);
            last.1.push('\n');
        }
    }
    out
}

/// The sparse patterns of every non-cone checkout of a job, one list per checkout step.
fn sparse_lists(job: &str) -> Vec<Vec<String>> {
    let lines: Vec<&str> = job.lines().collect();
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if l.trim() != "sparse-checkout-cone-mode: false" {
            continue;
        }
        let start = lines[i..]
            .iter()
            .position(|x| x.trim_start().starts_with("sparse-checkout: |"))
            .map(|p| i + p + 1);
        if let Some(s) = start {
            let ind = lines[s].len() - lines[s].trim_start().len();
            out.push(
                lines[s..]
                    .iter()
                    .take_while(|x| x.len() - x.trim_start().len() == ind && !x.trim().is_empty())
                    .map(|x| x.trim().to_string())
                    .collect(),
            );
        }
    }
    out
}

/// What is wrong: a lean job with other patterns than the profile's, a `reads` job with sparse lines, a stale `reads` line.
fn problems(profile_text: &str, workflow: &str) -> Vec<String> {
    let (excludes, reads) = profile(profile_text);
    let want = lean_patterns(&excludes);
    let all = jobs(workflow);
    let mut bad = Vec::new();
    for (id, text) in &all {
        let lists = sparse_lists(text);
        for l in &lists {
            if *l != want {
                bad.push(format!(
                    "{id}: its sparse patterns differ from the `exclude lean` lines of the profile file"
                ));
            }
        }
        if !lists.is_empty() && reads.iter().any(|(j, _)| j == id) {
            bad.push(format!("{id}: reads an excluded folder (a `reads` line) and has the lean patterns"));
        }
    }
    for (job, path) in &reads {
        if !all.iter().any(|(id, _)| id == job) {
            bad.push(format!("reads {job} {path}: no such job in ci.yml"));
        }
        if !excludes.contains(path) {
            bad.push(format!("reads {job} {path}: the path is not one of the `exclude lean` lines"));
        }
    }
    bad
}

#[test]
fn the_lean_jobs_of_ci_yml_leave_out_exactly_what_the_profile_says_and_read_none_of_it() {
    let root = root();
    let profile_text = std::fs::read_to_string(root.join("conformance/ci/checkout-profiles.txt")).unwrap();
    let workflow = std::fs::read_to_string(root.join(".gitea/workflows/ci.yml")).unwrap();
    assert_eq!(problems(&profile_text, &workflow), Vec::<String>::new());
    // The scan sees the jobs it is about (ER-33): the five lean ones.
    let lean: Vec<String> = jobs(&workflow)
        .into_iter()
        .filter(|(_, t)| !sparse_lists(t).is_empty())
        .map(|(i, _)| i)
        .collect();
    for want in ["quick", "crates", "crate", "kit", "app"] {
        assert!(lean.iter().any(|j| j == want), "{want} is not a lean job any more: {lean:?}");
    }
}

#[test]
fn positive_control_a_folder_left_out_of_a_job_that_needs_it_and_a_lean_job_that_reads_one_are_found() {
    let profile_text = "exclude lean pics/ a picture folder\nexclude lean apps/*/docs/images diagrams\nreads reader pics it reads them\n";
    let lean = "/*\n!/pics/\n!/apps/*/docs/images/\n";
    let job = |id: &str, patterns: &str| {
        let body: String = patterns.lines().map(|l| format!("            {l}\n")).collect();
        format!(
            "jobs:\n  {id}:\n    steps:\n      - uses: actions/checkout@x\n        with:\n          sparse-checkout-cone-mode: false\n          sparse-checkout: |\n{body}"
        )
    };
    // Control 0: the right lines in a job that reads nothing, and the reader without sparse lines, are fine.
    assert_eq!(
        problems(profile_text, &format!("{}\n{}", job("other", lean), "  reader:\n    steps:\n")),
        Vec::<String>::new()
    );
    // The profile file leaves out one more folder than the job's lines: found (a new exclusion is never half applied).
    let more = format!("{profile_text}exclude lean sheets/ new sheets\n");
    assert!(
        problems(&more, &job("other", lean))
            .iter()
            .any(|p| p.starts_with("other: its sparse patterns differ"))
    );
    // A job that reads an excluded folder is given the lean lines: found.
    assert!(
        problems(profile_text, &job("reader", lean))
            .iter()
            .any(|p| p.contains("reader: reads an excluded folder"))
    );
    // A stale `reads` line: a job that is gone, a path that is not excluded.
    let stale = "exclude lean pics/ x\nreads gone pics x\nreads other nowhere/ x\n";
    let found = problems(stale, &job("other", "/*\n!/pics/\n"));
    assert!(
        found.iter().any(|p| p.contains("no such job")) && found.iter().any(|p| p.contains("not one of the `exclude lean`")),
        "{found:?}"
    );
}

// ---------------------------------------------------------------------------------------------------------------------------------
// `npm ci` exits 0 when a workspace member's folder is missing (cargo fails loudly), so a sparse job must never lack one.

/// Whether `path` is `pattern` or lies below it (`*` is one folder name).
fn is_under(path: &str, pattern: &str) -> bool {
    let (p, q): (Vec<&str>, Vec<&str>) = (path.split('/').collect(), pattern.split('/').collect());
    p.len() >= q.len() && q.iter().zip(&p).all(|(q, p)| *q == "*" || q == p)
}

/// What the root `package.json` lists under `workspaces`: folders, and patterns with a `*`.
fn workspace_entries(root: &Path) -> Vec<String> {
    let manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(root.join("package.json")).unwrap()).unwrap();
    manifest["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g.as_str().unwrap().to_string())
        .collect()
}

/// The folders of the root package.json `workspaces` that hold a tracked package.json (the members `npm ci` installs).
fn workspace_members(root: &Path) -> Vec<String> {
    let globs = workspace_entries(root);
    let listed = paddock_dev::git_env::git()
        .args(["ls-files", "-z", "--", "*package.json"])
        .current_dir(root)
        .output()
        .unwrap();
    String::from_utf8(listed.stdout)
        .unwrap()
        .split('\0')
        .filter_map(|f| f.strip_suffix("/package.json"))
        .filter(|dir| {
            globs
                .iter()
                .any(|g| dir.split('/').count() == g.split('/').count() && is_under(dir, g))
        })
        .map(String::from)
        .collect()
}

/// The workspace members a lean checkout would lack: a member folder that is, or lies below, an excluded path.
fn members_left_out(members: &[String], excludes: &[String]) -> Vec<String> {
    members
        .iter()
        .filter(|m| excludes.iter().any(|e| is_under(m, e)))
        .cloned()
        .collect()
}

#[test]
fn no_workspace_member_of_the_root_package_json_is_left_out_of_the_lean_checkout() {
    let root = root();
    let text = std::fs::read_to_string(root.join("conformance/ci/checkout-profiles.txt")).unwrap();
    let (excludes, _) = profile(&text);
    let members = workspace_members(&root);
    let named: Vec<String> = workspace_entries(&root).into_iter().filter(|e| !e.contains('*')).collect();
    assert!(!named.is_empty(), "package.json names no workspace (ER-33)");
    for name in &named {
        assert!(members.contains(name), "the scan misses `{name}`: it sees {members:?} (ER-33)");
    }
    assert_eq!(members_left_out(&members, &excludes), Vec::<String>::new());
}

#[test]
fn positive_control_an_exclusion_that_takes_a_workspace_member_is_found() {
    let members = ["ui".to_string(), "apps/debrief/app".to_string()];
    assert_eq!(
        members_left_out(&members, &["apps/*/docs/images".to_string()]),
        Vec::<String>::new()
    );
    assert_eq!(members_left_out(&members, &["apps/*/app".to_string()]), ["apps/debrief/app"]);
    assert_eq!(members_left_out(&members, &["ui".to_string()]), ["ui"]);
}

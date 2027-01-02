//! The tests of the plan record: what the plan job writes, what the reader finds, and ci.yml's side of it.

use super::*;
use crate::ci_runs::testutil::{Fake, zip_of};
use serde_json::{Value, json};

const API: &str = "https://gitea.invalid/api/v1/repos/o/r/actions";
const LINE: &str = "plan scope: {\"v\":3}";

/// Run 7 with these artifacts and, of artifact 9, this download.
fn run_7(artifacts: Vec<Value>, zip: Option<Vec<u8>>) -> Result<Option<String>, String> {
    let mut f = Fake::default();
    f.json(&format!("{API}/runs/7"), json!({"id": 7}));
    f.json(
        &format!("{API}/runs/7/artifacts?name={ARTIFACT_NAME}&limit=50&page=1"),
        json!({"total_count": artifacts.len(), "artifacts": artifacts}),
    );
    if let Some(zip) = zip {
        f.zip(&format!("{API}/artifacts/9/zip"), zip);
    }
    scope_of_run(&mut Client::new(&mut f, "https://gitea.invalid", "o/r", "t"), 7)
}

fn artifact(expired: bool) -> Vec<Value> {
    vec![json!({"id": 9, "name": ARTIFACT_NAME, "expired": expired})]
}

/// The plan job's record with [`LINE`], as the upload step sends it, and what was logged.
fn saved(env: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    let mut said = Vec::new();
    save_scope(env, LINE, &mut |l| said.push(l.to_string()));
    said
}

#[test]
fn the_line_the_plan_job_saves_is_the_line_the_reader_finds() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("plan-record").join(RECORD_FILE);
    let name = paddock_testkit::path::text(&file);
    let said = saved(&|k| (k == RECORD_FILE_ENV).then(|| name.clone()));
    assert!(said.len() == 1 && !said[0].contains("::warning::"), "{said:?}");
    let written = std::fs::read(&file).unwrap();
    // The name of the field is read by the tool on main while a branch lands.
    assert_eq!(serde_json::from_slice::<Value>(&written).unwrap(), json!({"scope": LINE}));
    assert_eq!(
        run_7(artifact(false), Some(zip_of("record.json", &written, true))),
        Ok(Some(LINE.to_string()))
    );
}

#[test]
fn a_plan_that_is_given_no_file_writes_none_and_one_that_cannot_be_written_is_a_warning() {
    assert!(saved(&|_| None).is_empty());
    let dir = tempfile::tempdir().unwrap();
    // A file stands where the folder should be.
    std::fs::write(dir.path().join("plan-record"), "x").unwrap();
    let name = paddock_testkit::path::text(dir.path().join("plan-record").join(RECORD_FILE));
    let said = saved(&|k| (k == RECORD_FILE_ENV).then(|| name.clone()));
    assert!(
        said.len() == 1 && said[0].starts_with("::warning::the plan record was not written"),
        "{said:?}"
    );
}

#[test]
fn a_run_that_the_server_does_not_have_is_no_run_without_a_record() {
    let mut f = Fake::default();
    let said = scope_of_run(&mut Client::new(&mut f, "https://gitea.invalid", "o/r", "t"), 8);
    assert_eq!(said, Err("the server has no run 8".to_string()));
}

#[test]
fn a_run_without_the_record_has_no_line_and_one_that_cannot_be_read_is_an_error() {
    // No artifact, an expired one, and the record of a run from before the line was kept there.
    assert_eq!(run_7(vec![], None), Ok(None));
    assert_eq!(run_7(artifact(true), None), Ok(None));
    let old = json!({"version": 1, "commit": "abcdef0", "at": 1, "reach": {}, "selected": {}}).to_string();
    assert_eq!(run_7(artifact(false), Some(zip_of(RECORD_FILE, old.as_bytes(), true))), Ok(None));
    for (what, zip) in [
        ("no JSON", zip_of(RECORD_FILE, b"not a record", false)),
        ("a damaged download", b"PK not really a zip".to_vec()),
        ("another file", zip_of("other.json", b"{}", false)),
    ] {
        assert!(run_7(artifact(false), Some(zip)).is_err(), "{what}");
    }
}

#[test]
fn a_zip_entry_is_read_stored_or_deflated_and_bounded() {
    let data = b"{\"a\":1}".repeat(50);
    for deflate in [false, true] {
        assert_eq!(
            unzip_one(&zip_of("record.json", &data, deflate), "record.json", 1 << 20).unwrap(),
            data
        );
    }
    assert!(
        unzip_one(&zip_of("record.json", &data, true), "record.json", 10)
            .unwrap_err()
            .contains("larger")
    );
    assert!(
        unzip_one(&zip_of("x.json", &data, false), "record.json", 1 << 20)
            .unwrap_err()
            .contains("record.json")
    );
    assert!(unzip_one(b"", "record.json", 1 << 20).is_err());
    let z = zip_of("record.json", &data, false);
    assert!(unzip_one(&z[..z.len() - 5], "record.json", 1 << 20).is_err(), "a truncated zip");
}

// ---- ci.yml writes nothing to the repository ----

use paddock_ci_config::yaml::{self, Node};

/// The upload action's prefix: the Gitea fork of v4 (docs/research/2026-11-ci-artifacts-v4.md).
const UPLOAD_ACTION: &str = "ChristopherHX/gitea-upload-artifact@";

/// What in a workflow gives write access to the repository or pushes a ref: a `contents: write` (or `write-all`) permission at any
/// level, and a step that runs `git push` or `update-ref` (read through the YAML model, not by a text match, ER-42).
fn repository_writes(doc: &Node) -> Vec<String> {
    let mut out = Vec::new();
    let mut perms: Vec<(String, &Node)> = Vec::new();
    if let Some(p) = doc.get("permissions") {
        perms.push(("the workflow".into(), p));
    }
    for (id, job) in doc.get("jobs").map(Node::entries).unwrap_or_default() {
        if let Some(p) = job.get("permissions") {
            perms.push((format!("job {id}"), p));
        }
        for step in job.get("steps").map(Node::items).unwrap_or_default() {
            let run = step.get_text("run").unwrap_or("");
            if run.contains("git push") || run.contains("update-ref") || run.contains("refs/paddock/plan-records") {
                out.push(format!("job {id} pushes a ref (line {})", step.line));
            }
        }
    }
    for (who, p) in perms {
        match p.text() {
            Some("write-all") => out.push(format!("{who} has write-all")),
            Some(_) => {}
            None => {
                if p.get_text("contents") == Some("write") {
                    out.push(format!("{who} has contents: write"));
                }
            }
        }
    }
    out
}

fn ci_yml() -> Node {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.gitea/workflows/ci.yml");
    yaml::parse(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn ci_yml_has_no_contents_write_and_pushes_no_ref() {
    let doc = ci_yml();
    assert_eq!(repository_writes(&doc), Vec::<String>::new());
    assert_eq!(doc.get("permissions").and_then(|p| p.get_text("contents")), Some("read"));
    // Positive controls: the check sees each way of writing.
    for (bad, what) in [
        ("permissions:\n  contents: write\njobs: {}\n", "contents: write"),
        ("permissions: write-all\njobs: {}\n", "write-all"),
        (
            "jobs:\n  a:\n    permissions:\n      contents: write\n    steps: []\n",
            "job a has contents: write",
        ),
        ("jobs:\n  a:\n    steps:\n      - run: git push origin HEAD\n", "pushes a ref"),
        ("jobs:\n  a:\n    steps:\n      - run: git update-ref refs/x HEAD\n", "pushes a ref"),
    ] {
        let found = repository_writes(&yaml::parse(bad).unwrap()).join("; ");
        assert!(found.contains(what), "{bad:?} gave {found:?}");
    }
}

#[test]
fn the_plan_job_uploads_the_record_as_the_runs_artifact_for_the_retention() {
    let doc = ci_yml();
    let plan = doc.get("jobs").and_then(|j| j.get("plan")).expect("the plan job");
    let uploads: Vec<&Node> = plan
        .get("steps")
        .map(Node::items)
        .unwrap_or_default()
        .iter()
        .filter(|s| s.get_text("uses").is_some_and(|u| u.starts_with(UPLOAD_ACTION)))
        // the plan job also hands its ./dev to the installer legs (`dev-tool-linux`); this is about the record's upload
        .filter(|s| s.get("with").and_then(|w| w.get_text("name")) == Some(ARTIFACT_NAME))
        .collect();
    assert_eq!(uploads.len(), 1, "the plan job has one upload step of the record");
    let with = uploads[0].get("with").expect("with");
    assert_eq!(with.get_text("name"), Some(ARTIFACT_NAME));
    assert_eq!(with.get_text("retention-days"), Some(RETENTION_DAYS.to_string().as_str()));
    // The Gitea fork of the v4 action: the REST API lists only v4 artifacts, and upstream v4 refuses Gitea. One pin in the file (ER-26).
    let pins: std::collections::BTreeSet<&str> = doc
        .get("jobs")
        .map(Node::entries)
        .unwrap_or_default()
        .iter()
        .flat_map(|(_, j)| j.get("steps").map(Node::items).unwrap_or_default())
        .filter_map(|s| s.get_text("uses"))
        .filter(|u| u.starts_with(UPLOAD_ACTION))
        .collect();
    assert_eq!(pins.len(), 1, "one pin of upload-artifact: {pins:?}");
    // The file it uploads is the one the plan step writes.
    let path = with.get_text("path").unwrap_or("");
    let plan_step_env = plan
        .get("steps")
        .map(Node::items)
        .unwrap_or_default()
        .iter()
        .find(|s| s.get_text("id") == Some("plan"))
        .and_then(|s| s.get("env"))
        .and_then(|e| e.get_text("PLAN_RECORD_FILE"))
        .expect("the plan step names PLAN_RECORD_FILE");
    assert!(plan_step_env.ends_with(&format!("/plan-record/{RECORD_FILE}")), "{plan_step_env}");
    assert!(path.contains("plan-record"), "{path}");
}

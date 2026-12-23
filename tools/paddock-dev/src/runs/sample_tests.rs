// ci-runs-reader: the tests serve an invented run through the one Gitea reader; no pass/fail verdict on a commit
//! `runs why` and `runs log` on a run of a repository that is not this one (`tests/fixtures/sample-repo`): its workflow, its jobs and its words.

use super::why::{LandingFiles, why};
use super::why_text::why_text;
use crate::ci_runs::client::Client;
use crate::ci_runs::testutil::Fake;
use crate::run_settings::Settings;
use serde_json::{Value, json};
use std::path::Path;

const API: &str = "https://gitea.invalid/api/v1/repos/else/where";

fn job(id: u64, name: &str, from: &str, to: &str, steps: Value) -> Value {
    let at = |t: &str| format!("2026-12-23T{t}Z");
    json!({
        "id": id, "run_id": 3, "head_sha": "ab12", "name": name, "status": "completed", "conclusion": "success", "runner_name": "box",
        "created_at": at("10:00:00"), "started_at": at(from), "completed_at": at(to), "steps": steps,
    })
}

#[test]
fn a_run_of_another_repository_is_explained_by_its_own_settings() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sample-repo");
    let settings = Settings::read(&repo).unwrap();
    let mut f = Fake::default();
    let step = json!({"name": "Make the parts", "conclusion": "success", "status": "completed",
        "started_at": "2026-12-23T10:01:00Z", "completed_at": "2026-12-23T10:11:00Z"});
    let jobs = [
        job(1, "plan", "10:00:00", "10:00:50", json!([])),
        job(2, "parts", "10:01:00", "10:11:00", json!([step])),
    ];
    let run = json!({
        "id": 3, "path": "build.yml@refs/heads/x", "event": "push", "status": "completed", "conclusion": "success", "head_sha": "ab12",
        "head_branch": "x", "created_at": "2026-12-23T10:00:00Z", "started_at": "2026-12-23T10:00:00Z",
        "completed_at": "2026-12-23T10:11:00Z", "run_attempt": 1,
    });
    f.json(&format!("{API}/actions/runs/3"), run.clone());
    f.json(
        &format!("{API}/actions/runs?limit=50&page=1"),
        json!({"total_count": 1, "workflow_runs": [run]}),
    );
    f.json(
        &format!("{API}/actions/jobs?limit=50&page=1"),
        json!({"total_count": 2, "jobs": jobs}),
    );
    f.file(
        &format!("{API}/raw/ci/build.yml?ref=ab12"),
        &std::fs::read_to_string(repo.join("ci/build.yml")).unwrap(),
    );
    f.log(1, "2026-12-23T10:00:01.0000000Z planning\n");
    f.log(
        2,
        "2026-12-23T10:01:00.0000000Z cc part.c\n2026-12-23T10:08:00.0000000Z checking part 1\n2026-12-23T10:11:00.0000000Z done\n",
    );
    let files = LandingFiles {
        texts: Vec::new(),
        unread: Vec::new(),
    };
    let mut c = Client::new(&mut f, "https://gitea.invalid", "else/where", "t");
    let text = why_text(&why(&mut c, &settings, &files, 3, &[]).unwrap());
    let lines: Vec<&str> = text.lines().collect();
    let parts = lines.iter().find(|l| l.contains("parts")).unwrap();
    assert!(text.contains("compile 7m") && text.contains("test 3m"), "{parts}\n{text}");
}
